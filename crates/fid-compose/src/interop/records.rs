//! Resolve transcriptions and their immutable source identity at this head.
use super::*;
pub(super) type Rows = BTreeMap<Uuid, Vec<ResultRow>>;

pub(super) fn rows(tree: &Tree, view: &dyn StateView) -> Result<Rows, BusError> {
    let mut rows = Rows::new();
    for id in tree.tree_order() {
        let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcribed_result") else { continue };
        for (stage, slot) in element.slots() {
            let Some(digest) = slot.digest else { continue };
            let result = fields(payload(view, &digest)?)?;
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
                .with(Field::Status, text(decision, "outcome")?)
                .with(Field::DecisionRule, text(decision, "rule")?)
                .with(Field::Uec, "UEC-0")
                .with(Field::RecordStatus, text(result, "status")?)
                .with(Field::EvaluationBasis, text(result, "evaluation_basis")?)
                .with(Field::SourceSoftware, text(record, "source_software")?)
                .with(Field::SourceVersion, text(record, "source_version")?)
                .with(Field::TimestampText, text(record, "imported_at")?);
            for (source, key, field) in [
                (value, "unit", Field::Unit),
                (result, "part", Field::PartId),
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
pub(super) fn stages<'a>(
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
    Ok((stages, run.unwrap_or(lo).to_string()))
}
