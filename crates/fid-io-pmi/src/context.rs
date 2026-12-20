//! Evidence-only proposals from AP242. A proposal has no adoption operation (IO.CAD.PMI.CTX).
use crate::{read::Meter, PmiError};
use fid_io_step::{P21File, Param, StepHeaderInfo, StepText};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dialect {
    AsmeY145,
    IsoGps,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    OriginatingSystem,
    Entity(u64),
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Evidence {
    pub source: Source,
    pub dialect: Dialect,
    pub edition: Option<String>,
    pub cue: &'static str,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposedSpecContext {
    pub dialect: Dialect,
    pub edition: Option<String>,
    pub evidence: Vec<Evidence>,
}
impl ProposedSpecContext {
    pub const fn status(&self) -> &'static str {
        "proposed"
    }
}
/// Explicitly named cues only. A plain tolerance kind, vendor name or bare
/// ISO reference to the exchange format does not establish a dialect.
pub const EVIDENCE_TABLE: &[(&str, Dialect)] = &[
    ("ISO_GPS", Dialect::IsoGps),
    ("ISO_1101", Dialect::IsoGps),
    ("COMMON_ZONE", Dialect::IsoGps),
    ("COMBINED_ZONE", Dialect::IsoGps),
    ("ASME_Y14_5", Dialect::AsmeY145),
    ("ASME_Y14_5_2018", Dialect::AsmeY145),
];
fn text_cues(
    value: &StepText,
    source: Source,
    items: &mut BTreeSet<Evidence>,
    meter: &mut Meter,
) -> Result<(), PmiError> {
    // Include conversion to untrusted text and its uppercase scratch copy.
    let bytes = value.len() as u64;
    meter.step(bytes.saturating_mul(5))?;
    let scratch = bytes.saturating_mul(4);
    meter.charge(scratch)?;
    let upper = value.to_untrusted().as_display().to_string().to_ascii_uppercase();
    for (cue, dialect) in [
        ("ASME Y14.5", Dialect::AsmeY145),
        ("ISO GPS", Dialect::IsoGps),
        ("ISO 1101", Dialect::IsoGps),
        ("ISO 5459", Dialect::IsoGps),
        ("ISO 8015", Dialect::IsoGps),
    ] {
        for (i, _) in upper.match_indices(cue) {
            let tail = upper.get(i + cue.len()..).unwrap_or_default();
            if upper.get(..i).and_then(|s| s.chars().next_back()).is_some_and(|c| c.is_ascii_alphanumeric())
                || tail.starts_with(|c: char| c.is_ascii_alphanumeric())
            {
                continue;
            }
            meter.charge(256)?;
            let year = tail
                .trim_start_matches([' ', ':', '-'])
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .filter(|y| y.len() == 4)
                .map(str::to_owned);
            items.insert(Evidence { source: source.clone(), dialect, edition: year, cue });
        }
    }
    meter.release(scratch);
    Ok(())
}
fn modifier(name: &str, id: u64, items: &mut BTreeSet<Evidence>, meter: &mut Meter) -> Result<(), PmiError> {
    if let Some(&(cue, dialect)) = EVIDENCE_TABLE.iter().find(|&&(s, _)| s == name) {
        meter.charge(256)?;
        let edition = (cue == "ASME_Y14_5_2018").then(|| "2018".to_string());
        items.insert(Evidence { source: Source::Entity(id), dialect, edition, cue });
    }
    Ok(())
}
pub(crate) fn propose(
    file: &P21File,
    header: &StepHeaderInfo,
    meter: &mut Meter,
) -> Result<Option<ProposedSpecContext>, PmiError> {
    let mut found = BTreeSet::new();
    text_cues(&header.originating_system, Source::OriginatingSystem, &mut found, meter)?;
    for (&id, entity) in &file.data {
        meter.step(1)?;
        for (kind, params) in &entity.parts {
            meter.step(1)?;
            let name = kind.as_str();
            let reference = matches!(
                name,
                "STANDARD"
                    | "DOCUMENT"
                    | "DOCUMENT_REFERENCE"
                    | "EXTERNAL_SOURCE"
                    | "STANDARD_REFERENCE"
                    | "APPLIED_DOCUMENT_REFERENCE"
                    | "EXTERNALLY_DEFINED_ITEM"
                    | "SPECIFICATION_REFERENCE"
            );
            if !(reference || name.contains("TOLERANCE") || name.contains("MODIFIER")) {
                continue;
            }
            let mut stack_cost = (params.len() as u64).saturating_mul(16);
            meter.charge(stack_cost)?;
            let mut stack = params.iter().collect::<Vec<_>>();
            while let Some(p) = stack.pop() {
                meter.step(1)?;
                match p {
                    Param::Typed(t, inner) => {
                        modifier(t.as_str(), id, &mut found, meter)?;
                        stack.push(inner)
                    }
                    Param::List(list) => {
                        let added = (list.len() as u64).saturating_mul(16);
                        meter.charge(added)?;
                        stack_cost = stack_cost.saturating_add(added);
                        stack.extend(list)
                    }
                    Param::Enum(t) => modifier(t.as_str(), id, &mut found, meter)?,
                    Param::Str(s) if reference => text_cues(s, Source::Entity(id), &mut found, meter)?,
                    _ => (),
                }
            }
            meter.release(stack_cost);
        }
    }
    let Some(first) = found.first() else { return Ok(None) };
    let dialect = if found.iter().all(|e| e.dialect == first.dialect) { first.dialect } else { Dialect::Unknown };
    let mut years = found.iter().filter_map(|e| e.edition.as_ref()).collect::<BTreeSet<_>>();
    let edition = if dialect != Dialect::Unknown && years.len() == 1 { years.pop_first().cloned() } else { None };
    Ok(Some(ProposedSpecContext { dialect, edition, evidence: found.into_iter().collect() }))
}
