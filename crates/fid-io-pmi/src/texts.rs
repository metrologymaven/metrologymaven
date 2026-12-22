//! The texts of the drawing that a file has as data, and where they are told
//! (REQ-IO.CAD.PMI.TOL-012 and -014).

use crate::dat::{own, DatMapOut, ASPECT};
use crate::dim::{text_of, texts_as, word, DimMapOut, Remark};
use crate::read::Meter;
use crate::tol::TolMapOut;
use crate::{PmiError, PmiGraph, PmiKind, INDEX_COST};
use fid_io_reg::UntrustedText;
use std::collections::{BTreeMap, BTreeSet};

/// The aspects that have a text, by their faces.
pub(crate) struct FaceTexts {
    aspects: BTreeMap<u64, Vec<u64>>,
    /// The labels of all datums. A text that is one says nothing more.
    labels: BTreeSet<String>,
}

impl FaceTexts {
    pub(crate) fn of(graph: &PmiGraph, meter: &mut Meter) -> Result<FaceTexts, PmiError> {
        let mut aspects: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        for n in graph.texts.keys() {
            meter.step(1)?;
            for face in graph.items.get(n).map(|i| i.links.as_slice()).unwrap_or_default() {
                meter.step(1)?;
                meter.charge(INDEX_COST)?;
                aspects.entry(*face).or_default().push(*n);
            }
        }
        let mut labels = BTreeSet::new();
        if !aspects.is_empty() {
            for d in graph.items.values().filter(|i| i.kind == PmiKind::Datum) {
                meter.charge(INDEX_COST)?;
                labels.extend(text_of(own(d, "DATUM", 0, ASPECT)).filter(|t| t.len() <= 8).map(word));
            }
        }
        Ok(FaceTexts { aspects, labels })
    }

    /// Tells the texts of aspects whose faces are all among `faces`, except those that `out` has.
    /// `faces` has none twice. Says whether there is one.
    pub(crate) fn tell(
        &self,
        graph: &PmiGraph,
        faces: &[u64],
        meter: &mut Meter,
        out: &mut Vec<Remark>,
    ) -> Result<bool, PmiError> {
        if self.aspects.is_empty() {
            return Ok(false);
        }
        let mut hits: BTreeMap<u64, usize> = BTreeMap::new();
        for face in faces {
            meter.step(1)?;
            for aspect in self.aspects.get(face).into_iter().flatten() {
                meter.step(1)?;
                let count = hits.entry(*aspect).or_default();
                *count = count.saturating_add(1);
            }
        }
        let known: BTreeSet<u64> = out.iter().map(|r| r.entity).collect();
        let mut found = Vec::new();
        for (aspect, count) in hits {
            if graph.items.get(&aspect).is_some_and(|i| i.links.len() == count) {
                texts_as(graph, aspect, "text_on_these_faces", meter, &mut found)?;
            }
        }
        found.retain(|r| !known.contains(&r.entity) && !self.labels.contains(r.text.as_display().to_string().trim()));
        let any = !found.is_empty();
        out.extend(found);
        Ok(any)
    }
}

/// A text of the file that no result tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextLeft {
    /// The entity number of the property.
    pub entity: u64,
    /// What the file ties it to.
    pub on: u64,
    /// The text; `None` if the reader could not read it.
    pub text: Option<UntrustedText>,
}

/// Every text of the file that is in no remark of the results, by the entity it is tied to
/// (REQ-IO.CAD.PMI.TOL-014). Texts of spaces only are left out.
pub fn texts_left(graph: &PmiGraph, dims: &DimMapOut, datums: &DatMapOut, tolerances: &TolMapOut) -> Vec<TextLeft> {
    let mut told: BTreeSet<u64> = BTreeSet::new();
    let mut add = |remarks: &[Remark]| {
        told.extend(remarks.iter().filter(|r| matches!(r.what, "text" | "text_on_these_faces")).map(|r| r.entity));
    };
    dims.characteristics.iter().for_each(|d| add(&d.remarks));
    dims.basics.iter().chain(&dims.untoleranced).for_each(|d| add(&d.remarks));
    for d in &datums.datums {
        add(&d.remarks);
        d.targets.iter().for_each(|t| add(&t.remarks));
    }
    datums.systems.iter().for_each(|s| add(&s.remarks));
    tolerances.tolerances.iter().for_each(|t| add(&t.remarks));
    let mut out = Vec::new();
    for (&on, properties) in &graph.texts {
        for p in properties.iter().filter(|p| !told.contains(&p.entity)) {
            let text = p.texts.iter().map(word).collect::<Vec<_>>().join(" ");
            if p.texts.is_empty() || !text.trim().is_empty() {
                let text = (!p.texts.is_empty()).then(|| UntrustedText::from_string(text));
                out.push(TextLeft { entity: p.entity, on, text });
            }
        }
    }
    out
}
