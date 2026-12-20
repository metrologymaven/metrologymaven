//! Export only if every provisional interpretation will remain visible.
use crate::csv::{
    map::{ColumnMap, Field},
    out::ResultRow,
};
pub use fid_gdt::chars::interp::Interpretation;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelCapability {
    Field,
    Extension,
    InheritedFromReport,
    None,
}
impl LabelCapability {
    pub fn csv(map: &ColumnMap) -> Self {
        if map.has_field(Field::Interpretation) {
            Self::Field
        } else {
            Self::None
        }
    }
    pub fn report(renderer: Option<&str>) -> Self {
        if renderer == Some("RPT.MODEL.FMT") {
            Self::InheritedFromReport
        } else {
            Self::None
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelPlan {
    pub per_record: Vec<(String, Interpretation)>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportError {
    pub record: String,
    pub target: &'static str,
}
impl ExportError {
    pub fn code(&self) -> &'static str {
        "interpretation_label_unsupported"
    }
}
pub fn ensure_interpretation_label(
    rows: &[ResultRow],
    capability: LabelCapability,
    target: &'static str,
) -> Result<LabelPlan, ExportError> {
    let mut per_record = vec![];
    for r in rows {
        let label = match r.get(Field::Interpretation) {
            // Legacy rows have no interpretation. A blank cell must never imply approval.
            None => continue,
            Some("signed_off") => Interpretation::SignedOff,
            Some("provisional") if capability != LabelCapability::None => Interpretation::Provisional,
            _ => return Err(ExportError { record: r.result_id().to_owned(), target }),
        };
        per_record.push((r.result_id().into(), label));
    }
    Ok(LabelPlan { per_record })
}
