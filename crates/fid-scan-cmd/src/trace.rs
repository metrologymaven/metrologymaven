//! What happened to an element before it was read: earlier steps that changed the shape, and
//! registrations whose pose is in doubt.
use super::*;
use fid_scan_mesh::ShapeChange;

/// An earlier step that changed the shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub command: String,
    /// What it made.
    pub element: Uuid,
    pub change: ShapeChange,
}

#[derive(Debug, Clone, Default)]
pub struct Trace {
    /// Every step once, an earlier one before those made from it.
    pub steps: Vec<Step>,
    /// The displacements of the steps in metres, summed along the way that gives most.
    pub displacement: f64,
    /// What pair registrations said of their poses.
    pub fits: Vec<PairFit>,
}

impl Trace {
    pub fn value(&self) -> CValue {
        let count = |v: u64| CValue::Num(v as f64);
        let steps = self.steps.iter().map(|s| {
            obj([
                ("added_points", count(s.change.added_points)),
                ("added_triangles", count(s.change.added_triangles)),
                ("command", text(&s.command)),
                ("element", text(&s.element.to_string())),
                ("max_displacement", CValue::Num(s.change.max_displacement)),
                ("removed_points", count(s.change.removed_points)),
                ("removed_triangles", count(s.change.removed_triangles)),
            ])
        });
        obj([("max_displacement", CValue::Num(self.displacement)), ("steps", CValue::Arr(steps.collect()))])
    }
}

/// The warnings of registrations: every code once, then every sentence once.
pub(crate) fn warnings<'a>(fits: impl Iterator<Item = &'a PairFit> + Clone) -> Vec<&'a str> {
    let mut all: Vec<&str> = Vec::new();
    let codes = fits.clone().flat_map(|f| f.warnings.iter().copied());
    for w in codes.chain(fits.filter_map(|f| f.weakness.as_deref())) {
        if !all.contains(&w) {
            all.push(w);
        }
    }
    all
}

impl Project {
    /// The step that made `id` and its inputs.
    fn made(&self, id: Uuid) -> (Option<Step>, Vec<Uuid>) {
        let element = self.elements.get(&id);
        let entry = self
            .journal
            .iter()
            .find(|e| e.command.to_string() != recompute::COMMAND && e.outputs.iter().any(|(o, _)| *o == id));
        let inputs: Vec<Uuid> = match (entry, element) {
            (Some(e), _) => e.inputs.iter().map(|(i, _)| *i).collect(),
            // A version whose command is not in the journal names the content it was made from.
            (None, Some(Element::DerivedMesh(m))) => {
                let named = |e: &Element| matches!(e, Element::DerivedMesh(_)) && m.inputs().contains(&e.digest());
                self.elements.iter().filter(|(_, e)| named(e)).map(|(i, _)| *i).collect()
            }
            _ => Vec::new(),
        };
        let points = |e: Option<&Element>| match e {
            Some(Element::Cloud(c)) => c.data.len(),
            _ => 0,
        };
        let (command, change) = match (element, entry) {
            (Some(Element::DerivedMesh(m)), _) => (m.op().name().to_string(), *m.change()),
            (Some(e @ Element::Cloud(_)), Some(entry)) => {
                let before: u64 = inputs.iter().map(|i| points(self.elements.get(i))).sum();
                // Of a pair registered together, each scan is a version of its own input.
                let removed = if entry.command.name().starts_with("cloud.register_") {
                    0
                } else {
                    before.saturating_sub(points(Some(e)))
                };
                (entry.command.name().to_string(), ShapeChange { removed_points: removed, ..Default::default() })
            }
            _ => return (None, inputs),
        };
        (change.is_some().then_some(Step { command, element: id, change }), inputs)
    }

    /// Follows `id` back through the versions and the journal, as far as the project still has them.
    pub fn trace(&self, id: Uuid) -> Trace {
        let mut out = Trace::default();
        let mut sums: BTreeMap<Uuid, f64> = BTreeMap::new();
        let mut seen: BTreeSet<Uuid> = BTreeSet::from([id]);
        let mut todo = vec![(id, None::<(Option<Step>, Vec<Uuid>)>)];
        while let Some((at, made)) = todo.pop() {
            let Some((step, inputs)) = made else {
                let (step, inputs) = self.made(at);
                let new: Vec<Uuid> = inputs.iter().copied().filter(|i| seen.insert(*i)).collect();
                todo.push((at, Some((step, inputs))));
                todo.extend(new.into_iter().rev().map(|i| (i, None)));
                continue;
            };
            let mut most = 0.;
            for i in &inputs {
                let before = sums.get(i).copied().unwrap_or(0.);
                if before > most {
                    most = before;
                }
            }
            sums.insert(at, most + step.as_ref().map_or(0., |s| s.change.max_displacement));
            out.steps.extend(step);
            if let Some(Element::Cloud(c)) = self.elements.get(&at) {
                let Some(r) = &c.registration else { continue };
                // A pose that was accepted although the solver had not settled is in doubt as well.
                let open = PairFit {
                    warnings: vec!["not_converged"],
                    condition_number: None,
                    pose_uncertainty: None,
                    weakness: None,
                };
                let unsettled = (r.marker.status().as_str() != "converged").then_some(open);
                for fit in r.fit.clone().into_iter().chain(unsettled) {
                    if !out.fits.contains(&fit) {
                        out.fits.push(fit);
                    }
                }
            }
        }
        out.displacement = sums.get(&id).copied().unwrap_or(0.);
        out
    }

    /// Names in the report of a comparison what happened to its inputs before.
    pub(crate) fn name_changed(&self, spec: &Spec, pending: &mut Pending) {
        let CValue::Obj(report) = &mut pending.report else { return };
        if !spec.id.starts_with("compare.") {
            return;
        }
        let traces: Vec<(Uuid, Trace)> = pending.inputs.iter().map(|id| (*id, self.trace(*id))).collect();
        report.extend(named(&traces));
    }
}

/// The members `changed_inputs` and `registration_warnings` of a report, those that say something.
pub fn named(traces: &[(Uuid, Trace)]) -> Vec<(String, CValue)> {
    let mut out = Vec::new();
    let changed: Vec<CValue> = traces
        .iter()
        .filter(|(_, t)| !t.steps.is_empty())
        .map(|(id, t)| {
            let mut row = t.value();
            if let CValue::Obj(o) = &mut row {
                o.insert("element".into(), text(&id.to_string()));
            }
            row
        })
        .collect();
    if !changed.is_empty() {
        out.push(("changed_inputs".to_string(), CValue::Arr(changed)));
    }
    let said = warnings(traces.iter().flat_map(|(_, t)| &t.fits));
    if !said.is_empty() {
        out.push(("registration_warnings".to_string(), CValue::Arr(said.into_iter().map(text).collect())));
    }
    out
}
