//! Resolve transcriptions and their immutable source identity at this head.
use super::*;
use fid_io_res::trans::model::compare::stored_outcome;
pub(super) type Rows = BTreeMap<Uuid, Vec<ResultRow>>;

/// The characteristics that the rows of a file can be linked to.
pub(super) struct Characteristics {
    pub by_id: BTreeSet<String>,
    pub by_name: BTreeMap<String, String>,
    pub ambiguous: BTreeSet<String>,
    pub plan: Option<String>,
}

/// Match against live project data in the destination run, which has one plan. A name shared by
/// different IDs cannot establish a link, even if one was encountered first. Neither can an ID that two
/// QIF documents give to characteristics with different names: each document counts from 1.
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
    // For each ID the name that each QIF document gives it, and the IDs of each name.
    let mut ids = BTreeMap::<String, BTreeMap<Uuid, Option<String>>>::new();
    let mut names = BTreeMap::<String, BTreeSet<String>>::new();
    let mut add = |id: &str, name: Option<&str>, document: Option<Uuid>| {
        let name = name.filter(|n| !n.trim().is_empty());
        let of = ids.entry(id.to_owned()).or_default();
        if let Some(document) = document {
            of.insert(document, name.map(str::to_owned));
        }
        if let Some(name) = name {
            names.entry(name.to_owned()).or_default().insert(id.to_owned());
        }
    };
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
                add(text(r, "characteristic")?, name, None);
            } else {
                qif_items(data, &mut |item, name, _| add(item, name, Some(*id)))?;
            }
        }
    }
    let several = |of: &BTreeMap<Uuid, Option<String>>| of.values().collect::<BTreeSet<_>>().len() > 1;
    let (ambiguous, ids): (BTreeMap<_, _>, BTreeMap<_, _>) = ids.into_iter().partition(|(_, of)| several(of));
    let ambiguous: BTreeSet<String> = ambiguous.into_keys().collect();
    let by_name = names.into_iter().filter(|(_, ids)| ids.len() == 1);
    // The ID that the name leads to has to say which characteristic it is.
    let by_name = by_name.filter_map(|(name, ids)| Some((name, ids.into_iter().next()?)));
    let by_name = by_name.filter(|(_, id)| !ambiguous.contains(id)).collect();
    let plan = crate::decisions::plan_of(tree, view, target)?.map(|p| p.to_string());
    Ok(Characteristics { by_id: ids.into_keys().collect(), by_name, ambiguous, plan })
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

/// A QIF document: its element, the stage it is in, and ID and QIF type of each of its characteristics.
pub(crate) type PlanDocument = (Uuid, Uuid, Vec<(String, String)>);

/// What was imported with one of `ids` and refers to it: the results of a record of a transcription and
/// the entities of a QIF document. Each with the one it needs.
pub(crate) fn members_of(
    tree: &Tree,
    view: &dyn StateView,
    ids: &BTreeSet<Uuid>,
) -> Result<Vec<(Uuid, Uuid)>, BusError> {
    let digests: BTreeMap<fid_types::Digest, Uuid> = ids
        .iter()
        .filter_map(|id| tree.element(id))
        .filter(|e| matches!(e.type_id(), "results.transcription_record" | "qif.document"))
        .flat_map(|e| e.slots().values().filter_map(|s| s.digest).map(|d| (d, e.id())))
        .collect();
    let mut out = Vec::new();
    if digests.is_empty() {
        return Ok(out);
    }
    for e in tree.elements() {
        if !matches!(e.type_id(), "results.transcribed_result" | "qif.entity") {
            continue;
        }
        for digest in e.slots().values().filter_map(|s| s.digest) {
            let value = fields(payload(view, &digest)?)?;
            let of = match value.get("record") {
                Some(record) => text(fields(record)?, "digest")?,
                None => text(value, "document")?,
            };
            if let Some(needs) = fid_types::Digest::parse(of).ok().and_then(|d| digests.get(&d)) {
                out.push((e.id(), *needs));
            }
        }
    }
    Ok(out)
}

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
        let id = *id;
        let Some(e) = tree.element(&id).filter(|e| e.type_id() == "qif.document") else { continue };
        for (stage, slot) in e.slots() {
            let Some(digest) = slot.digest.filter(|_| live.contains(stage)) else { continue };
            if stopped() {
                return Err(failure("cancelled"));
            }
            let mut items = Vec::new();
            qif_items(payload(view, &digest)?, &mut |id, _, kind| items.push((id.to_owned(), kind.to_owned())))?;
            out.push((id, *stage, items));
        }
    }
    Ok(out)
}

pub(super) fn rows(tree: &Tree, view: &dyn StateView) -> Result<Rows, BusError> {
    rows_in(tree, view, None)
}

/// [`rows`], of one stage only if `only` names one: what is wrong in another stage is not its business.
fn rows_in(tree: &Tree, view: &dyn StateView, only: Option<&Uuid>) -> Result<Rows, BusError> {
    let mut rows = Rows::new();
    for id in tree.tree_order() {
        let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcribed_result") else { continue };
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
            let mut row = ResultRow::new(text(result, "id")?)
                .with(Field::CharacteristicId, text(result, "characteristic")?)
                .with(Field::Actual, text(value, "text")?)
                .with(Field::Status, stored_outcome(stored).ok_or_else(|| failure("missing outcome"))?)
                .with(Field::DecisionRule, text(decision, "rule")?)
                .with(Field::Uec, "UEC-0")
                .with(Field::RecordStatus, text(result, "status")?)
                .with(Field::EvaluationBasis, text(result, "evaluation_basis")?)
                .with(Field::SourceSoftware, text(record, "source_software")?)
                .with(Field::SourceVersion, text(record, "source_version")?)
                .with(Field::TimestampText, text(record, "imported_at")?);
            if let Some(Str(n)) = result.get("source_occurrence") {
                row = row.with_source_occurrence(n.parse().map_err(bad)?);
            }
            for (source, key, field) in [
                (value, "unit", Field::Unit),
                (result, "part", Field::PartId),
                (result, "measurand", Field::CharacteristicName),
                (reported, "lower_limit", Field::LowerLimit),
                (reported, "upper_limit", Field::UpperLimit),
            ] {
                if let Some(Str(v)) = source.get(key) {
                    row = row.with(field, v);
                }
            }
            rows.entry(*stage).or_default().push(row);
        }
    }
    Ok(rows)
}

/// The parts that the results of `stage` name, and the pieces that the fields `K0014` of their AQDEF files name,
/// which no field of a result takes.
pub(crate) fn named(tree: &Tree, view: &dyn StateView, stage: &Uuid) -> Result<crate::part_names::Named, BusError> {
    let mut out = crate::part_names::Named::default();
    let mut read = BTreeSet::new();
    for id in tree.tree_order() {
        let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcribed_result") else { continue };
        let Some(digest) = element.slots().get(stage).and_then(|slot| slot.digest) else { continue };
        let result = fields(payload(view, &digest)?)?;
        if let Some(Str(part)) = result.get("part") {
            out.parts.extend(Some(part.trim().to_owned()).filter(|name| !name.is_empty()));
        }
        let record = fid_types::Digest::parse(text(fields(get(result, "record")?)?, "digest")?).map_err(bad)?;
        if !read.insert(record) {
            continue;
        }
        if let Some(CValue::Arr(raw)) = fields(payload(view, &record)?)?.get("raw_fields") {
            let raw = raw.iter().filter_map(|line| match line {
                Str(line) => line.split_once(' '),
                _ => None,
            });
            let piece = raw.filter(|(key, _)| key.split('/').next() == Some("K0014"));
            out.pieces.extend(piece.map(|(_, name)| name.trim().to_owned()).filter(|name| !name.is_empty()));
        }
    }
    Ok(out)
}

/// The results of `stage`, for whoever shows them ([`fid_run::play::results`]).
pub(crate) fn measured(
    tree: &Tree,
    view: &dyn StateView,
    stage: &Uuid,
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
    Ok(rows_in(tree, view, Some(stage))?.remove(stage).unwrap_or_default().into_iter().map(one).collect())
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
