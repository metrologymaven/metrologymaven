//! `stats.save_dataset@1` with single options in place of one definition (REQ-RPT.STATS.DSET.DEF-008 to 013).
//! What the caller leaves out is taken by the program only where it is known, and the answer lists it.

use crate::dataset::{
    comparable, DataError, ExclusionReason, Materialised, Snapshot, DEFAULT_MAX_CANDIDATES, TIME_ORDER,
    TIME_ORDER_LOCAL,
};
use crate::definition::{DataSetDef, OrderKey, RowsAre};
use crate::dispatch::{bad, DispatchError};
use crate::invoke::{obj, text};
use fid_canon::CValue::{self, Arr, Null, Str};
use std::collections::BTreeMap;

type Params = BTreeMap<String, CValue>;

const ALL: &str = "all";
const EVERY_RUN: &str = "every run of the project";
const EVERY_CHAR: &str = "every characteristic that has results";
const ROWS_CLEAR: &str = "no file leaves open whether its values are of several pieces";

fn default(option: &str, value: CValue, reason: &str) -> CValue {
    obj([("option", text(option)), ("value", value), ("reason", text(reason))])
}

fn sentence(detail: &str) -> DispatchError {
    DispatchError { code: "bad_params", detail: format!("bad_params: {detail}") }
}

type Request = (DataSetDef, Vec<CValue>);

/// The definition to save and what the caller did not say about it. It is `def`, or it comes from the
/// options, with what is known at this snapshot.
pub(crate) fn request(p: &Params, source: &Snapshot) -> Result<Request, DispatchError> {
    let option = p.keys().find(|k| *k != "def");
    match (p.get("def"), option) {
        (Some(def), None) => Ok((DataSetDef::parse(def)?, Vec::new())),
        (Some(_), Some(option)) => {
            Err(sentence(&format!("give the whole definition as `def` or its parts as single options, not both; `{option}` stands beside `def`")))
        }
        (None, _) if !p.contains_key("name") => {
            Err(sentence("the data set needs a name: give `name`, or the whole definition as `def`"))
        }
        (None, _) => from_options(p, source),
    }
}

/// `all` for a list that is left out or says that one word.
fn selection(p: &Params, key: &'static str) -> Result<Option<CValue>, DispatchError> {
    match p.get(key) {
        None => Ok(None),
        Some(Arr(items)) if matches!(items.as_slice(), [Str(only)] if only == ALL) => Ok(Some(text(ALL))),
        Some(list @ Arr(items)) if !items.is_empty() => Ok(Some(list.clone())),
        Some(_) => Err(bad(key)),
    }
}

fn from_options(p: &Params, source: &Snapshot) -> Result<Request, DispatchError> {
    let mut defaults = Vec::new();
    let mut def = Params::new();
    let from = if let Some(query) = p.get("query") {
        if p.contains_key("runs") || p.contains_key("stages") {
            return Err(sentence(
                "a saved query already says which results it takes; give no `runs` or `stages` with it",
            ));
        }
        obj([("query", query.clone())])
    } else {
        let runs = selection(p, "runs")?.unwrap_or_else(|| {
            defaults.push(default("runs", text(ALL), EVERY_RUN));
            text(ALL)
        });
        let mut from = Params::from([("runs".into(), runs)]);
        if let Some(stages) = p.get("stages") {
            from.insert("stages".into(), stages.clone());
        }
        CValue::Obj(from)
    };
    def.insert("source".into(), from);
    let chars = selection(p, "chars")?.unwrap_or_else(|| {
        defaults.push(default("chars", text(ALL), EVERY_CHAR));
        text(ALL)
    });
    def.insert("chars".into(), chars);
    for key in ["id", "name", "rows_are"] {
        if let Some(value) = p.get(key) {
            def.insert(key.into(), value.clone());
        }
    }
    let order = p.get("order").cloned().unwrap_or_else(|| text(OrderKey::RunTime.as_str()));
    def.insert("order".into(), order);
    let def = DataSetDef::parse(&CValue::Obj(def))?;
    def.validate(source)?;
    // The data are looked at only to see whether something has to be asked.
    let data = match source.materialise(&def, DEFAULT_MAX_CANDIDATES) {
        Err(DataError::RowsUnclear(id)) => {
            return Err(DispatchError {
                code: "stats.rows_unclear",
                detail: format!(
                    "stats.rows_unclear: a file has several values of characteristic {id} and does not say what they \
                     are; give `rows_are`: `{}` if each is of a part of its own, `{}` if one part was measured several \
                     times",
                    RowsAre::Pieces.as_str(),
                    RowsAre::Repeats.as_str()
                ),
            })
        }
        other => other,
    };
    if !p.contains_key("order") {
        let why = time_order(&data?).map_err(|why| DispatchError {
            code: "stats.order_unknown",
            detail: format!(
                "stats.order_unknown: {why}; give `order`: `part-sequence` if the rows of the files stand in the order \
                 in which the parts were made, `run-time` for the order of the stated times, or `stage`"
            ),
        })?;
        defaults.push(default("order", text(OrderKey::RunTime.as_str()), why));
    }
    if !p.contains_key("rows_are") {
        defaults.push(default("rows_are", Null, ROWS_CLEAR));
    }
    Ok((def, defaults))
}

/// What the order of the times rests on, or why it is not the order of the values.
fn time_order(data: &Materialised) -> Result<&'static str, String> {
    let mut why = Err("there are no results yet".to_owned());
    for column in &data.chars {
        let name = &column.characteristic;
        if column.excluded.iter().any(|(_, reason)| *reason == ExclusionReason::MissingOrderKey) {
            return Err(format!("not every value of characteristic {name} has a time that this program can read"));
        }
        if !comparable(column) {
            return Err(format!("some times of characteristic {name} state their time zone and some do not"));
        }
        let same =
            |pair: &[crate::dataset::Reading]| matches!(pair, [a, b] if a.key.0 == b.key.0 && a.piece != b.piece);
        if column.entries.windows(2).any(same) {
            return Err(format!("several parts have the same time for characteristic {name}"));
        }
        if !column.entries.is_empty() && why != Ok(TIME_ORDER_LOCAL) {
            why = Ok(column.order_note().unwrap_or(TIME_ORDER));
        }
    }
    why
}

/// The answer to the save, with the choices that were not the caller's.
pub(crate) fn answer(mut saved: CValue, defaults: Vec<CValue>) -> CValue {
    if let CValue::Obj(fields) = &mut saved {
        fields.insert("defaults".into(), Arr(defaults));
    }
    saved
}
