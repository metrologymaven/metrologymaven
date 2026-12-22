//! Batch bindings and results. File formats belong to the I/O layer.
//! Rows are numbered from one. Header errors use row zero.
use crate::RunRecord;
use fid_program::output::{is_serial, SERIAL};
use fid_program::{check_binding, Binding, BoundValue, ParamDecl, ParamType};
use fid_registry::{Catalogue, QuantityCatalogue};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CellError {
    pub row: usize,
    pub column: String,
    pub code: &'static str,
}
fn header(name: &str) -> (&str, Option<&str>) {
    if let Some((k, u)) = name.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
        if !u.is_empty() && !k.trim_end().is_empty() {
            return (k.trim_end(), Some(u));
        }
    }
    (name, None)
}
fn cell(ty: ParamType, s: &str, u: Option<&str>) -> Result<BoundValue, &'static str> {
    // Quantities never pass through f64. Only the program's native JSON
    // integer/number types require decoding to a numeric BoundValue.
    if u.is_some() && ty != ParamType::Quantity {
        return Err("wrong_unit");
    }
    let wrong = || "wrong_type";
    Ok(match ty {
        ParamType::Quantity => {
            let (value, unit) = if let Some(u) = u {
                (s, u)
            } else {
                let (v, u) = s
                    .rsplit_once(char::is_whitespace)
                    .filter(|(v, u)| !v.is_empty() && !u.is_empty())
                    .ok_or("missing_unit")?;
                (v.trim_end(), u)
            };
            BoundValue::Quantity { value: value.to_owned(), unit: unit.to_owned() }
        }
        ParamType::Boolean => BoundValue::Bool(s.parse().map_err(|_| wrong())?),
        ParamType::Integer => {
            let integer = s.parse::<i64>().map_err(|_| wrong())?;
            if integer.unsigned_abs() > 9_007_199_254_740_991 {
                return Err(wrong());
            }
            BoundValue::Number(integer as f64)
        }
        ParamType::Number => BoundValue::Number(s.parse().map_err(|_| wrong())?),
        _ => BoundValue::Text(s.to_owned()),
    })
}
/// Takes the column `{serial}` out of `table`: the serial of each row's part, `None` in an empty
/// cell or without the column. No parameter can have that name, so the other columns stay
/// parameters. Cells beyond the header are reported here, where their numbers are still right.
pub fn take_serials(table: &mut Table) -> Result<Vec<Option<String>>, Vec<CellError>> {
    let mut places = table.header.iter().enumerate().filter(|(_, h)| *h == SERIAL).map(|(i, _)| i);
    let (first, second) = (places.next(), places.next());
    let Some(at) = first else { return Ok(vec![None; table.rows.len()]) };
    if second.is_some() {
        // The cells no longer fit the header, and nothing more is to be said about them.
        table.header.retain(|h| h != SERIAL);
        table.rows.clear();
        return Err(vec![CellError { row: 0, column: SERIAL.into(), code: "duplicate_column" }]);
    }
    let (width, mut errors, mut serials) = (table.header.len(), Vec::new(), Vec::new());
    table.header.remove(at);
    for (i, cells) in table.rows.iter_mut().enumerate() {
        let row = i.saturating_add(1);
        for column in width..cells.len() {
            errors.push(CellError { row, column: column.saturating_add(1).to_string(), code: "unknown_column" });
        }
        cells.truncate(width);
        let cell = if at < cells.len() { cells.remove(at) } else { String::new() };
        if !cell.is_empty() && !is_serial(&cell) {
            errors.push(CellError { row, column: SERIAL.into(), code: "bad_serial" });
        }
        serials.push((!cell.is_empty()).then_some(cell));
    }
    if errors.is_empty() {
        Ok(serials)
    } else {
        Err(errors)
    }
}
pub fn bindings_from_table(table: &Table, decls: &[ParamDecl]) -> Result<Vec<Binding>, Vec<CellError>> {
    let cat = Catalogue::geo_frame()
        .map_err(|_| vec![CellError { row: 0, column: String::new(), code: "catalogue_invalid" }])?;
    bindings_with_catalogue(table, decls, &cat)
}
pub fn bindings_with_catalogue(
    table: &Table,
    decls: &[ParamDecl],
    catalogue: &dyn QuantityCatalogue,
) -> Result<Vec<Binding>, Vec<CellError>> {
    let mut errors = Vec::new();
    let declared: BTreeMap<_, _> = decls.iter().map(|d| (d.name.as_str(), d.ty)).collect();
    let mut seen = BTreeSet::new();
    let columns: Vec<_> = table
        .header
        .iter()
        .map(|h| {
            let (name, u) = header(h);
            match declared.get(name) {
                None => {
                    errors.push(CellError { row: 0, column: name.into(), code: "unknown_column" });
                    None
                }
                Some(_) if !seen.insert(name) => {
                    errors.push(CellError { row: 0, column: name.into(), code: "duplicate_column" });
                    None
                }
                Some(ty) => Some((name, *ty, u)),
            }
        })
        .collect();
    let mut result = Vec::new();
    for (i, cells) in table.rows.iter().enumerate() {
        let row = i + 1;
        let mut binding = Binding::new();
        let mut bad = BTreeSet::new();
        for (column, s) in cells.iter().enumerate() {
            let Some(c) = columns.get(column) else {
                errors.push(CellError { row, column: (column + 1).to_string(), code: "unknown_column" });
                continue;
            };
            let Some((name, ty, u)) = *c else { continue };
            if s.is_empty() {
                continue;
            }
            match cell(ty, s, u) {
                Ok(value) => {
                    binding.insert(name.into(), value);
                }
                Err(code) => {
                    errors.push(CellError { row, column: name.into(), code });
                    bad.insert(name);
                }
            }
        }
        for e in check_binding(decls, &binding, catalogue) {
            let name = e.param().unwrap_or_default();
            if e.code() == "missing_parameter" && bad.contains(name) {
                continue;
            }
            errors.push(CellError { row, column: name.into(), code: e.code() });
        }
        if errors.is_empty() {
            result.push(binding)
        }
    }
    if errors.is_empty() {
        Ok(result)
    } else {
        errors.sort();
        errors.dedup();
        Err(errors)
    }
}
/// RunRecord stores execution facts. Result fields come from the caller's
/// immutable result snapshot at that run's head.
pub struct ResultRow<'a> {
    pub record: &'a RunRecord,
    pub results: &'a BTreeMap<String, String>,
}
pub fn results_table(records: &[ResultRow<'_>], columns: &[String]) -> Table {
    let mut header = vec!["run_id".into(), "row".into(), "outcome".into()];
    header.extend_from_slice(columns);
    let rows = records
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut row = vec![r.record.run_id().to_string(), (i + 1).to_string(), r.record.outcome().as_str().into()];
            row.extend(columns.iter().map(|col| r.results.get(col).cloned().unwrap_or_default()));
            row
        })
        .collect();
    Table { header, rows }
}
