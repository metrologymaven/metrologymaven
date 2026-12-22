//! Replacing an input and recomputing what depends on it, through the CORE dependency graph
//! (`fid-dep`, spec node `CORE.DEP.RECOMP`).
//!
//! Every journal entry is a dependency edge from its inputs to its outputs and the recorded command
//! that makes them. A recomputed element keeps its ID and gets the new content and digest; the pass
//! is one journal entry.
use super::*;
use fid_dep::{
    execute_recompute, propagate, EdgeIndex, EdgesSet, ElementRunOutput, ElementState, ElementStates, NeverCancel,
    NullProgress, OverlayEntity, OverlayView, RecomputeMode, RecomputeRunner, RecomputeScope, RecordedCommand,
};
use std::cell::RefCell;
use std::collections::BTreeSet;

pub(crate) const COMMAND: &str = "project.recompute_dependents@1";

fn failed(e: impl std::fmt::Display) -> Error {
    Error::with("scan.recompute_failed", e.to_string())
}
fn canon(d: Digest) -> fid_canon::Digest {
    fid_canon::Digest(d.to_bytes())
}

/// Runs a recorded command against the elements recomputed so far.
struct Runner(RefCell<Project>);
impl RecomputeRunner for Runner {
    fn run_element(
        &self,
        id: Uuid,
        recorded: &RecordedCommand,
        _: &OverlayView,
    ) -> std::result::Result<ElementRunOutput, String> {
        let mut p = self.0.borrow_mut();
        let (slot, element, meshed) =
            p.derive(&recorded.command, &recorded.args, id).map_err(|e| e.code.to_string())?;
        let digest = element.digest();
        p.elements.insert(id, element);
        if let Some(change) = meshed {
            p.meshed.insert(id, change);
        }
        let body = obj([("digest", text(digest.as_str())), ("output", CValue::Num(slot as f64))]);
        Ok(ElementRunOutput { output_digest: canon(digest), events: Vec::new(), updated_body: body })
    }
}

impl Project {
    /// Computes again the output `id` of a recorded command, without publishing it.
    fn derive(
        &self,
        command: &str,
        args: &CValue,
        id: Uuid,
    ) -> Result<(usize, Element, Option<fid_scan_mesh::ShapeChange>)> {
        let entry = self
            .journal
            .iter()
            .rev()
            .find(|e| e.command.to_string() == command && e.outputs.iter().any(|(o, _)| *o == id))
            .ok_or_else(bad)?;
        let slot = entry.outputs.iter().position(|(o, _)| *o == id).ok_or_else(bad)?;
        let spec = specs().find(|s| s.id == entry.command.name()).ok_or_else(bad)?;
        let made = self.compute(spec, &Args::new(spec, args)?, None)?;
        let (mut outputs, meshed) = (made.outputs, poly::change(&made.report));
        // Another number of outputs would silently drop or misplace an element.
        if outputs.len() != entry.outputs.len() {
            return Err(Error::new("scan.recompute_shape"));
        }
        Ok((slot, outputs.swap_remove(slot), meshed))
    }

    /// Replaces the content of an element that no command made and recomputes every dependent.
    /// Returns the recomputed elements in order. If one fails, nothing changes.
    pub fn replace_input(&mut self, id: Uuid, element: Element) -> Result<Vec<(Uuid, Digest)>> {
        let current = self.elements.get(&id).ok_or_else(bad)?;
        if std::mem::discriminant(current) != std::mem::discriminant(&element)
            || self.journal.iter().any(|e| e.outputs.iter().any(|(o, _)| *o == id))
        {
            return Err(Error::new("scan.not_replaceable"));
        }
        let mut commands = BTreeMap::new();
        // Every input comes before what depends on it: first what no command made, then the outputs in
        // journal order.
        let made: BTreeSet<Uuid> = self.journal.iter().flat_map(|e| e.outputs.iter().map(|(o, _)| *o)).collect();
        let mut edges: Vec<(Uuid, BTreeSet<Uuid>)> =
            self.elements.keys().filter(|k| !made.contains(k)).map(|k| (*k, BTreeSet::new())).collect();
        for entry in &self.journal {
            if entry.command.to_string() == COMMAND {
                continue;
            }
            for (out, _) in &entry.outputs {
                let recorded = RecordedCommand { command: entry.command.to_string(), args: entry.params.clone() };
                if commands.insert(*out, recorded).is_some() {
                    continue; // The same derivation asked for again.
                }
                let inputs = entry.inputs.iter().map(|(i, _)| *i).filter(|i| self.elements.contains_key(i));
                edges.push((*out, inputs.collect()));
            }
        }
        let sets = edges
            .iter()
            .map(|(id, inputs)| EdgesSet::from_set(*id, inputs))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(failed)?;
        let index = EdgeIndex::rebuild(sets.iter()).map_err(failed)?;
        let mut trial = self.clone();
        trial.elements.insert(id, element);
        let mut states = ElementStates::new();
        for key in trial.elements.keys() {
            states.insert(*key, ElementState::Current);
        }
        propagate(&index, &mut states, RecomputeMode::Manual, &[id], &[id]).map_err(failed)?;
        let mut base = BTreeMap::new();
        for (key, el) in &trial.elements {
            let body = obj([("digest", text(el.digest().as_str()))]);
            let state = states.get(key).unwrap_or(ElementState::Current);
            base.insert(*key, OverlayEntity::new("scan", body, state).map_err(failed)?);
        }
        let head = OverlayView::new(fid_canon::digest_bytes(b"scan"), base);
        let runner = Runner(RefCell::new(trial));
        let scope = RecomputeScope::AllOutdated;
        let done = execute_recompute(&index, &head, &commands, &scope, &runner, &NeverCancel, &NullProgress)
            .map_err(failed)?;
        if let Some(e) = done.committed.failed.first() {
            return Err(Error::with("scan.recompute_failed", format!("{} {}", e.id, e.code)));
        }
        let mut next = runner.0.into_inner();
        let outputs: Vec<(Uuid, Digest)> =
            done.committed.recomputed.iter().map(|r| (r.id, Digest::from_bytes(r.digest.0))).collect();
        next.journal.push(JournalEntry {
            command: CommandId::parse(COMMAND).map_err(|_| bad())?,
            params: scope.to_params(),
            inputs: vec![(id, next.elements.get(&id).ok_or_else(bad)?.digest())],
            outputs: outputs.clone(),
            result_digest: hash(&done.committed.to_value())?,
        });
        *self = next;
        Ok(outputs)
    }
}
