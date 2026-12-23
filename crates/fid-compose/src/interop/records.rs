//! Resolve transcriptions and their immutable source identity at this head.
use super::unchecked::{unchecked, Value};
use super::*;
use fid_io_res::trans::model::compare::stored_outcome;
pub(super) type Rows = BTreeMap<Uuid, Vec<ResultRow>>;

/// What an import links to: the IDs, the names that stand for one ID, and those that stand for several.
#[derive(Default)]
pub(super) struct Characteristics {
    pub ids: BTreeSet<String>,
    pub names: BTreeMap<String, String>,
    pub ambiguous: BTreeSet<String>,
}

impl Characteristics {
    /// A name shared by different IDs cannot establish a link, even if one was encountered first.
    pub fn add(&mut self, id: &str, name: Option<&str>) {
        self.ids.insert(id.to_owned());
        let Some(name) = name.filter(|n| !n.trim().is_empty() && !self.ambiguous.contains(*n)) else { return };
        if self.names.insert(name.to_owned(), id.to_owned()).is_some_and(|before| before != id) {
            self.names.remove(name);
            self.ambiguous.insert(name.to_owned());
        }
    }
}

/// Match against live project data in the destination run.
pub(super) fn characteristics(tree: &Tree, view: &dyn StateView, args: &Fields) -> Result<Characteristics, BusError> {
    let target = if let Some(Str(stage)) = args.get("stage") {
        match Uuid::parse(stage) {
            Ok(id) => tree.target_stage(Some(&id)),
            Err(_) => tree.stage_by_label(stage),
        }
        .map_err(bad)?
    } else {
        tree.active_stage()
    };
    let run = tree.stage(&target).map(|s| s.run());
    let stages =
        tree.live_stages().into_iter().filter(|id| tree.stage(id).map(|s| s.run()) == run).collect::<BTreeSet<_>>();
    let mut found = Characteristics::default();
    for id in tree.tree_order() {
        let Some(e) = tree.element(id).filter(|e| matches!(e.type_id(), "results.transcribed_result" | "qif.document"))
        else {
            continue;
        };
        for (stage, slot) in e.slots() {
            let Some(digest) = slot.digest.filter(|_| stages.contains(stage)) else { continue };
            let data = payload(view, &digest)?;
            if e.type_id() == "results.transcribed_result" {
                let r = fields(data)?;
                let name = match r.get("measurand") {
                    Some(Str(n)) => Some(n.as_str()),
                    _ => None,
                };
                found.add(text(r, "characteristic")?, name);
            } else {
                qif_items(data, &mut |id, name, _| found.add(id, name))?;
            }
        }
    }
    Ok(found)
}

/// The characteristics of a stored QIF document: ID, name and the name of the QIF type.
fn qif_items(data: &CValue, add: &mut dyn FnMut(&str, Option<&str>, &str)) -> Result<(), BusError> {
    let model = fid_qif::json::proj::from_json(data).map_err(|e| bad(e.code))?;
    let mut stack = vec![&model.root];
    while let Some(node) = stack.pop() {
        if node.ty.local.ends_with("CharacteristicItemType") {
            let id = node.attrs.get("id").ok_or_else(|| failure("missing QIF characteristic ID"))?;
            let name = node.children.iter().find(|c| c.name == "Name").map(|c| c.text.as_str());
            add(id, name, &node.ty.local);
        }
        stack.extend(&node.children);
    }
    Ok(())
}

/// A QIF document: the stage it is in, and ID and QIF type of each of its characteristics.
pub(crate) type PlanDocument = (Uuid, Vec<(String, String)>);

/// The characteristics of the imported QIF documents, whether or not anything has been measured: for
/// each document the stage it is in, and ID and QIF type of each. Removed stages are left out.
pub(crate) fn planned(
    tree: &Tree,
    view: &dyn StateView,
    stopped: &dyn Fn() -> bool,
) -> Result<Vec<PlanDocument>, BusError> {
    let live: BTreeSet<Uuid> = tree.live_stages().into_iter().collect();
    let mut out = Vec::new();
    for id in tree.tree_order() {
        let Some(e) = tree.element(id).filter(|e| e.type_id() == "qif.document") else { continue };
        for (stage, slot) in e.slots() {
            let Some(digest) = slot.digest.filter(|_| live.contains(stage)) else { continue };
            if stopped() {
                return Err(failure("cancelled"));
            }
            let mut items = Vec::new();
            qif_items(payload(view, &digest)?, &mut |id, _, kind| items.push((id.to_owned(), kind.to_owned())))?;
            out.push((*stage, items));
        }
    }
    Ok(out)
}

pub(super) fn rows(tree: &Tree, view: &dyn StateView) -> Result<Rows, BusError> {
    let left_out = crate::reporting::left_out(view, tree)?;
    rows_in(tree, view, None, &|id| if left_out.contains(id) { Use::Mark } else { Use::Take })
}

/// What becomes of a result.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    Take,
    /// Taken, and it says that the reports leave it out.
    Mark,
    Skip,
}

/// [`rows`], of one stage only if `only` names one: what is wrong in another stage is not its business.
fn rows_in(
    tree: &Tree,
    view: &dyn StateView,
    only: Option<&Uuid>,
    what: &dyn Fn(&Uuid) -> Use,
) -> Result<Rows, BusError> {
    let mut rows = Rows::new();
    let (mut values, mut places) = (Vec::new(), Vec::new());
    for id in tree.tree_order() {
        let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcribed_result") else { continue };
        let becomes = what(id);
        if becomes == Use::Skip {
            continue;
        }
        for (stage, slot) in element.slots().iter().filter(|(s, _)| only.is_none_or(|o| o == *s)) {
            let Some(digest) = slot.digest else { continue };
            let stored = payload(view, &digest)?;
            let result = fields(stored)?;
            let value = fields(get(result, "value")?)?;
            let reported = fields(get(result, "as_reported")?)?;
            let rec = fields(get(result, "record")?)?;
            let d = fid_types::Digest::parse(text(rec, "digest")?).map_err(bad)?;
            let record = fields(payload(view, &d)?)?;
            if text(rec, "id")? != text(record, "id")? {
                return Err(failure("transcription record mismatch"));
            }
            let decision = fields(get(result, "decision")?)?;
            let outcome = stored_outcome(stored).ok_or_else(|| failure("missing outcome"))?;
            let mut row = ResultRow::new(text(result, "id")?)
                .with(Field::CharacteristicId, text(result, "characteristic")?)
                .with(Field::Actual, text(value, "text")?)
                .with(Field::Status, outcome)
                .with(Field::DecisionRule, text(decision, "rule")?)
                .with(Field::Uec, "UEC-0")
                .with(Field::RecordStatus, text(result, "status")?)
                .with(Field::EvaluationBasis, text(result, "evaluation_basis")?)
                .with(Field::SourceSoftware, text(record, "source_software")?)
                .with(Field::SourceVersion, text(record, "source_version")?)
                .with_recorded_at(text(record, "imported_at")?);
            // Never the time of the import: whoever reads the file would take it for that of the measurement.
            if let Some(Obj(at)) = reported.get("measured_at") {
                row = row.with(Field::TimestampText, text(at, "text")?);
            }
            if result.get("unit_given") == Some(&Bool(true)) {
                row = row.with_given_unit();
            }
            if let Some(Str(n)) = result.get("source_occurrence") {
                row = row.with_source_occurrence(n.parse().map_err(bad)?);
            }
            for (source, key, field) in [
                (value, "unit", Field::Unit),
                (result, "part", Field::PartId),
                (result, "measurand", Field::CharacteristicName),
                (reported, "lower_limit", Field::LowerLimit),
                (reported, "upper_limit", Field::UpperLimit),
                (reported, "nominal", Field::Nominal),
            ] {
                if let Some(Str(v)) = source.get(key) {
                    row = row.with(field, v);
                }
            }
            let has_limits = row.get(Field::LowerLimit).or(row.get(Field::UpperLimit)).is_some();
            values.push(Value { element: *id, file: d, unit: row.get(Field::Unit).map(str::to_owned), has_limits });
            if becomes == Use::Mark {
                row.left_out_of_reports();
            }
            let rows = rows.entry(*stage).or_default();
            places.push((*stage, rows.len()));
            rows.push(row);
        }
    }
    for (stage, i) in unchecked(view, &values)?.into_iter().filter_map(|i| places.get(i)) {
        if let Some(row) = rows.get_mut(stage).and_then(|rows| rows.get_mut(*i)) {
            row.unit_not_compared();
        }
    }
    Ok(rows)
}
/// The results of `stage`, for whoever shows them ([`fid_run::play::results`]).
pub(crate) fn measured(
    tree: &Tree,
    view: &dyn StateView,
    stage: &Uuid,
) -> Result<Vec<fid_run::play::results::Measured>, BusError> {
    measured_but(tree, view, stage, &BTreeSet::new())
}

/// [`measured`] without the results in `but`.
pub(crate) fn measured_but(
    tree: &Tree,
    view: &dyn StateView,
    stage: &Uuid,
    but: &BTreeSet<Uuid>,
) -> Result<Vec<fid_run::play::results::Measured>, BusError> {
    let one = |r: ResultRow| {
        let get = |f: Field| r.get(f).map(str::to_owned);
        fid_run::play::results::Measured {
            characteristic: get(Field::CharacteristicId).unwrap_or_default(),
            name: get(Field::CharacteristicName),
            part: get(Field::PartId),
            value: get(Field::Actual).unwrap_or_default(),
            unit: get(Field::Unit),
            lower_limit: get(Field::LowerLimit),
            upper_limit: get(Field::UpperLimit),
            reported_outcome: get(Field::Status),
            source_software: get(Field::SourceSoftware),
        }
    };
    Ok(rows_in(tree, view, Some(stage), &|id| if but.contains(id) { Use::Skip } else { Use::Take })?
        .remove(stage)
        .unwrap_or_default()
        .into_iter()
        .map(one)
        .collect())
}

pub(super) fn stages<'a>(
    namespace: Uuid,
    tree: &'a Tree,
    input: &'a Rows,
    range: &'a str,
) -> Result<(Vec<command::Stage<'a>>, String), BusError> {
    let (a, b) = range.split_once("..").unwrap_or((range, range));
    let id = |name: &str| {
        if name == "active" {
            return Ok(tree.active_stage());
        }
        Uuid::parse(name).or_else(|_| tree.stage_by_label(name)).map_err(|_| missing("stage not found"))
    };
    let (lo, hi) = (id(a)?, id(b)?);
    let ordered = tree.live_stages();
    let pos = |id| ordered.iter().position(|s| *s == id).ok_or_else(|| missing("stage unavailable"));
    let selected = ordered.get(pos(lo)?..=pos(hi)?).ok_or_else(|| bad("invalid stage range"))?;
    let run = tree.stage(&lo).map(|s| s.run());
    // The stages of program runs share a Run container; a file is named by the run itself.
    let own = tree.stage(&lo).and_then(|s| crate::run_stage::run_of(namespace, &lo, s.label().as_untrusted_str()));
    let mut stages = vec![];
    for id in selected {
        if tree.stage(id).map(|s| s.run()) != run {
            return Err(bad("stages belong to different runs"));
        }
        let name = if *id == lo {
            a
        } else if *id == hi {
            b
        } else {
            tree.stage(id).ok_or_else(|| missing("stage unavailable"))?.label().as_untrusted_str()
        };
        stages.push(command::Stage { name, rows: input.get(id).map_or(&[], Vec::as_slice) });
    }
    Ok((stages, own.unwrap_or_else(|| run.unwrap_or(lo).to_string())))
}
