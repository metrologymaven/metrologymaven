//! CSV, TSV and XLSX imports via a versioned column map.
use crate::{
    csv::{
        map::{self, ColumnMap, Field, FieldType, Layout},
        out, units, xlsx,
    },
    exchange::*,
    trans::model::{SkippedRow, SourceText},
};
use fid_io_reg::{Budget, Principal};
use std::collections::BTreeMap;
pub const COMMAND: &str = "import.results_csv@1";
struct Row {
    line: usize,
    cells: BTreeMap<usize, String>,
}
fn delimited(bytes: &[u8], map: &ColumnMap) -> Result<Vec<Row>> {
    let d = map.dialect();
    let text = map::decode_utf8(bytes).map_err(|_| Error::malformed(1, "utf8"))?;
    if let Some(i) = text.split('\n').position(|s| s.len() > LINE) {
        return Err(Error::malformed(i + 1, "line_limit"));
    }
    let mut line = 1;
    out::split_records(text, d.line_ending().terminator())
        .into_iter()
        .map(|s| {
            if s.len() > LINE {
                return Err(Error::malformed(line, "line_limit"));
            }
            let cells =
                d.decode_record(s).map_err(|_| Error::malformed(line, "record"))?.into_iter().enumerate().collect();
            let row = Row { line, cells };
            line += 1 + s.bytes().filter(|b| *b == b'\n').count();
            Ok(row)
        })
        .collect()
}
fn workbook(bytes: &[u8], name: &str, warnings: &mut Vec<(&'static str, String)>) -> Result<Vec<Row>> {
    let book =
        xlsx::selected(bytes, Budget::new(Principal::Script, &Default::default()).map_err(|e| e.code())?, Some(name))
            .map_err(|e| e.code())?;
    let sheet = book.sheets.iter().find(|s| s.name.raw() == name).ok_or("sheet_not_found")?;
    Ok(sheet
        .table()
        .into_iter()
        .map(|(r, cols)| {
            let cells = cols
                .into_iter()
                .map(|(c, cell)| {
                    let value = cell.value();
                    if cell.kind == xlsx::Kind::Formula {
                        warnings.push((
                            if value.is_ok() { "formula_cached_value_used" } else { "no_cached_value" },
                            sheet.position((r, c)),
                        ))
                    }
                    ((c - 1) as usize, value.unwrap_or("").into())
                })
                .collect();
            Row { line: r as usize, cells }
        })
        .collect())
}
/// Resolve an explicitly supplied map through the same root authority as the data.
pub fn load_map(roots: &fid_io_reg::RootSet, principal: Principal, source: Option<&str>) -> Result<ColumnMap> {
    let file = roots.resolve_import(principal, source.ok_or("colmap_required")?).map_err(|e| e.code())?;
    map::load_user_map(file.file).map_err(|e| e.code().into())
}
pub fn import(
    bytes: &[u8],
    map: Option<&ColumnMap>,
    sheet: Option<&str>,
    skip: bool,
    input: &Input<'_>,
) -> Result<Batch> {
    let map = map.ok_or("colmap_required")?;
    if map.layout() != Layout::Long {
        return Err("colmap_layout_unsupported".into());
    }
    if bytes.len() > MAX_INPUT {
        return Err("limit_exceeded".into());
    }
    let mut warnings = vec![];
    let workbook_input = bytes.starts_with(b"PK\x03\x04");
    let sheet = sheet.filter(|_| workbook_input);
    let mut rows = if workbook_input {
        workbook(bytes, sheet.ok_or("sheet_required")?, &mut warnings)?
    } else {
        delimited(bytes, map)?
    }
    .into_iter();
    let mut headers = vec![];
    if map.dialect().header() {
        let row = rows.next().ok_or("malformed")?;
        for (i, v) in row.cells {
            headers.resize(i + 1, String::new());
            if let Some(h) = headers.get_mut(i) {
                *h = v
            }
        }
    }
    let hdr = headers.iter().map(String::as_str).collect::<Vec<_>>();
    let mut slots = vec![];
    for (i, c) in map.columns().iter().enumerate() {
        let pos = if map.dialect().header() {
            c.locate(&hdr, i).map_err(|_| Error::malformed(1, c.field))?
        } else {
            c.index.map(|i| i as usize)
        };
        if pos.is_none() && c.required {
            return Err(Error::malformed(1, c.field));
        }
        if let Some(pos) = pos {
            slots.push((c, pos))
        }
    }
    let numbers = slots.iter().filter(|(c, _)| c.field.field_type() == FieldType::Decimal);
    let named = units::Named::new(numbers.filter_map(|(c, i)| Some((c.field, *hdr.get(*i)?))));
    warnings.extend(named.unknown().map(|text| ("unit_of_heading_unknown", text)));
    if let Some(column) = named.contradiction() {
        return Err(Error { code: "units_contradict", at: "1".to_owned(), column });
    }
    let mut dropped = vec![];
    let mut skipped = vec![];
    let mut values = vec![];
    let mut normalized = 0;
    let mut software = None;
    let mut doubt = None;
    for row in rows {
        let mut changed = 0;
        let mut fields = BTreeMap::new();
        let mut parse = || -> Result<_> {
            for &(c, i) in &slots {
                let fail = || {
                    Error::malformed(
                        sheet.map_or_else(
                            || row.line.to_string(),
                            |s| format!("{s}!{}", xlsx::a1((row.line as u32, i as u32 + 1))),
                        ),
                        c.field,
                    )
                };
                let Some(raw) = row.cells.get(&i).filter(|s| !s.trim().is_empty()) else {
                    if c.required {
                        return Err(fail());
                    }
                    continue;
                };
                let v = if c.field.field_type() == FieldType::Decimal {
                    let s = if workbook_input && raw.contains('.') {
                        // Native numeric cells are point-decimal regardless of the CSV dialect.
                        map.dialect().from_point_decimal(raw).map_err(|_| fail())?;
                        raw.clone()
                    } else {
                        map.dialect().to_point_decimal(raw).map_err(|_| fail())?
                    };
                    changed += usize::from(&s != raw);
                    s
                } else {
                    raw.clone()
                };
                fields.insert(c.field, v);
            }
            let char_id = input.link(
                fields.get(&Field::CharacteristicId).map(String::as_str),
                fields.get(&Field::CharacteristicName).map(String::as_str),
            )?;
            if let Some(name) = fields.get(&Field::SourceSoftware) {
                if software.as_ref().is_some_and(|old| old != name) {
                    return Err(Error::malformed(row.line, "source_software"));
                }
                software = Some(name.clone())
            }
            let unit = fields.get(&Field::Unit);
            if let Some(column) = unit.and_then(|unit| named.against(unit, |f| fields.contains_key(&f))) {
                return Err(Error { code: "unit_not_of_heading", at: row.line.to_string(), column });
            }
            doubt = doubt.take().or_else(|| unit.and_then(|unit| named.doubt(unit, |f| fields.contains_key(&f))));
            Ok(source_row(&fields, char_id))
        };
        match parse() {
            Ok(r) => {
                normalized += changed;
                values.push(r)
            }
            Err(mut e) if skip => {
                if e.at.is_empty() {
                    e.at = row.line.to_string();
                }
                let said = |field| {
                    let (_, i) = slots.iter().find(|(c, _)| c.field == field)?;
                    row.cells.get(i).filter(|s| !s.trim().is_empty()).map(|s| SourceText::new(s))
                };
                skipped.push(SkippedRow {
                    at: e.at.clone(),
                    // A field, and not the sentence about it.
                    column: if e.code == "unit_not_of_heading" { "unit".to_owned() } else { e.column.clone() },
                    reason: e.code,
                    characteristic: said(Field::CharacteristicId).or_else(|| said(Field::CharacteristicName)),
                    value: said(Field::Actual),
                    status: said(Field::Status),
                });
                dropped.push(e)
            }
            Err(e) => return Err(e),
        }
    }
    let mut batch = input.batch(bytes, "results_csv", software.as_deref(), &values, vec![], skipped)?;
    batch.map = Some(map.identity().to_cvalue());
    batch.dropped = dropped;
    warnings.extend(doubt.map(|text| ("unit_of_heading_unclear", text)));
    batch.warnings = warnings;
    batch.normalized = normalized;
    Ok(batch)
}
