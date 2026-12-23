//! The texts of the drawing that a file has as data, and where they are told
//! (REQ-IO.CAD.PMI.TOL-012 and -014).

use crate::callouts::{self, lines, plain, raw, REMARK};
use crate::dat::{own, DatMapOut, ASPECT};
use crate::dim::{text_of, texts_as, word, DimMapOut, Remark};
use crate::read::Meter;
use crate::tol::TolMapOut;
use crate::{CalloutKind, PmiError, PmiGraph, PmiKind, INDEX_COST};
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
/// (REQ-IO.CAD.PMI.TOL-014), also those of callouts that were not found to agree with everything
/// they are about. Texts of spaces only, and callouts that repeat another text, are left out.
pub fn texts_left(graph: &PmiGraph, dims: &DimMapOut, datums: &DatMapOut, tolerances: &TolMapOut) -> Vec<TextLeft> {
    let mut told: BTreeSet<u64> = BTreeSet::new();
    let mut words: BTreeSet<String> = BTreeSet::new();
    // Dimensions, datums and tolerances: a callout about two of them has to be told or found right for each.
    let mut by_kind: [BTreeSet<u64>; 3] =
        [&dims.callouts, &datums.callouts, &tolerances.callouts].map(|l| l.iter().copied().collect());
    let mut add = |kind: usize, remarks: &[Remark]| {
        for r in remarks {
            if matches!(r.what, "text" | "text_on_these_faces") {
                told.insert(r.entity);
                words.insert(plain(&r.text.as_display().to_string().replace("\\u{a}", " ")));
            } else if r.what == REMARK {
                by_kind.get_mut(kind).map(|k| k.insert(r.entity));
            }
        }
    };
    dims.characteristics.iter().for_each(|d| add(0, &d.remarks));
    dims.basics.iter().chain(&dims.untoleranced).for_each(|d| add(0, &d.remarks));
    for d in &datums.datums {
        add(1, &d.remarks);
        d.targets.iter().for_each(|t| add(1, &t.remarks));
    }
    datums.systems.iter().for_each(|s| add(1, &s.remarks));
    tolerances.tolerances.iter().for_each(|t| add(2, &t.remarks));
    let mut out = Vec::new();
    let mut listed: BTreeSet<u64> = BTreeSet::new();
    let from_callouts: BTreeSet<u64> = graph.callouts.iter().map(|c| c.entity).collect();
    for (&on, properties) in &graph.texts {
        for p in properties.iter().filter(|p| !told.contains(&p.entity)) {
            let text = lines(&p.texts);
            listed.insert(p.entity);
            let new = words.insert(plain(&text));
            if from_callouts.contains(&p.entity) && !new {
                continue;
            }
            if p.texts.is_empty() || !text.trim().is_empty() {
                let text = (!p.texts.is_empty()).then(|| UntrustedText::from_string(text));
                out.push(TextLeft { entity: p.entity, on, text });
            }
        }
    }
    let labels: BTreeSet<&str> = datums.datums.iter().map(|d| d.label.as_str()).collect();
    // The label of each datum, by its entity and those of its features.
    let mut label_of: BTreeMap<u64, &str> = BTreeMap::new();
    for d in &datums.datums {
        label_of.extend(d.features.iter().map(|f| f.entity).chain([d.entity]).map(|n| (n, d.label.as_str())));
    }
    for c in graph.callouts.iter().filter(|c| c.what == CalloutKind::Text) {
        let kind = |n: &u64| match graph.items.get(n).map(|i| i.kind) {
            Some(PmiKind::Dimension) => Some(0),
            Some(PmiKind::Datum | PmiKind::DatumTarget) => Some(1),
            Some(PmiKind::Tolerance) => Some(2),
            _ => None,
        };
        let mut kinds: BTreeSet<usize> = c.about.iter().filter_map(kind).collect();
        let text = raw(&c.text);
        // A frame at a datum feature is no text about the datum.
        if kinds.is_empty() || callouts::blocks(&text).iter().any(|b| b.tag == Some("DTM")) {
            kinds.insert(1);
        }
        let fine = |k: &usize| by_kind.get(*k).is_some_and(|k| k.contains(&c.entity));
        if told.contains(&c.entity) || listed.contains(&c.entity) || kinds.iter().all(fine) {
            continue;
        }
        let text = callouts::told(&text);
        let known = plain(&text);
        // The label of its own datum says nothing new; that of another one is a contradiction.
        let mut own = c.about.iter().filter_map(|n| label_of.get(n)).peekable();
        let label = if own.peek().is_some() { own.any(|l| *l == known) } else { labels.contains(known.as_str()) };
        if !known.is_empty() && !label && words.insert(known) {
            out.push(TextLeft { entity: c.entity, on: c.on, text: Some(UntrustedText::from_string(text)) });
        }
    }
    out
}
