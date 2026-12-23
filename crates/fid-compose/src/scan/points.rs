//! The comparison points of `fid-scan-cpt` on the bus of the project (SCAN.CMP.CPT REQ-024).
//!
//! The project keeps no governing specs yet, so a point is compared and described and gets no record.
//! The event of the crate, with the identities that were drawn, is kept whole in the operation of the
//! project and is what replay runs again.
use super::*;
use fid_gdt::chars::dprof::{Branch, CharId};
use fid_gdt::chars::interp::RegisterView;
use fid_gdt::chars::spec::PlanId;
use fid_gdt::dmt_flow::status::{JournalExtract, JOURNAL_SCHEMA};
use fid_io_reg::Principal;
use fid_project::{ContainerKind, SystemSource};
use fid_replay::ReplayOutcome;
use fid_scan_cpt::{Env, Point, Source, State, DEFAULT_PLAN, EVALUATE};

/// The member of an operation that holds the event of the crate.
pub(super) const EVENT: &str = "points_event";

/// Whether `command` is one of a comparison point.
pub(super) fn is(command: &str) -> bool {
    let name = command.strip_suffix("@1").unwrap_or_default();
    fid_scan_cpt::specs().any(|s| s.id == name)
}

/// Whether `command` places the points of a scan on a nominal.
pub(super) fn places(command: &str, params: &V) -> bool {
    command.strip_suffix("@1") == Some(EVALUATE.id) && member(params, "actual").is_some()
}

/// Whether a command evaluates points.
pub(super) fn evaluates(command: &str) -> bool {
    command.strip_suffix("@1") == Some(EVALUATE.id)
}

/// The points whose latest result an evaluation makes anew.
pub(super) fn evaluated_by(command: &str, params: &V) -> BTreeSet<Uuid> {
    let Some(V::Arr(points)) = member(params, "points").filter(|_| evaluates(command)) else {
        return BTreeSet::new();
    };
    points.iter().filter_map(|p| if let V::Str(p) = p { Uuid::parse(p).ok() } else { None }).collect()
}

/// What is known against the alignment, by its codes.
fn doubts(alignment: Option<&V>) -> Option<Vec<String>> {
    let alignment = alignment?;
    if member(alignment, "alignment") == Some(&V::Null) {
        return Some(vec!["not_aligned".to_owned()]);
    }
    let Some(V::Arr(warnings)) = member(alignment, "warnings") else { return Some(Vec::new()) };
    let mut all: Vec<String> =
        warnings.iter().filter_map(|w| if let V::Str(w) = w { Some(w.clone()) } else { None }).collect();
    // Of an alignment it is known whether this scan is among what it was made from; of a frame it is not.
    let elsewhere = ["actual_not_an_input", "alignment_without_inputs"];
    if member(alignment, "alignment").is_some() && !all.iter().any(|w| elsewhere.contains(&w.as_str())) {
        all.push("made_from_this_scan".to_owned());
    }
    Some(all)
}

/// Whether an evaluation says of any of its places how large a defect could be missed.
fn sized(event: &V) -> bool {
    let told = |p: &V| member(p, "statement").is_some_and(|s| member(s, "could_miss").is_some());
    matches!(member(event, "points"), Some(V::Arr(points)) if points.iter().any(told))
}

impl Projection<'_> {
    /// How a person knows these points: by their names, those without one by their IDs.
    pub(super) fn called(&self, points: &[Uuid]) -> String {
        let one = |id: &Uuid| {
            let id = id.to_string();
            let known = CharId::parse(&id).and_then(|c| self.points.get(Branch::Working, &c));
            let name = known.and_then(|c| c.characteristic().parts().definition.name.as_ref());
            name.map_or(id.clone(), |n| format!("{} ({id})", n.as_str()))
        };
        points.iter().map(one).collect::<Vec<_>>().join(", ")
    }

    /// Runs `with` on the state of the points, which borrows the project for as long.
    fn with_points<T>(
        &mut self,
        alignment: Option<&V>,
        plan: Option<PlanId>,
        with: impl FnOnce(&mut State, &Env<'_>) -> Result<T, HandlerError>,
    ) -> Result<T, HandlerError> {
        let none = format!(r#"{{"entries":[],"schema":"{JOURNAL_SCHEMA}"}}"#);
        let journal = JournalExtract::load(none.as_bytes()).map_err(|_| invalid())?;
        let own = PlanId::parse(DEFAULT_PLAN).ok_or_else(invalid)?;
        let doubts = doubts(alignment);
        let env = Env {
            table: None,
            register: &RegisterView::none(&journal),
            statements: &BTreeMap::new(),
            plans: &std::iter::once(own).chain(plan).collect::<BTreeSet<_>>(),
            pose_doubts: doubts.as_deref(),
        };
        // The bus keeps what an agent does on a branch of its own, so all here is of one branch.
        let mut state = State::on_one_branch(std::mem::take(&mut self.project), std::mem::take(&mut self.points));
        let done = with(&mut state, &env);
        (self.project, self.points) = (state.project, state.gdt);
        done
    }

    /// Runs a command: its result, the event to keep and the outputs.
    pub(super) fn point_command(
        &mut self,
        view: &dyn StateView,
        command: &str,
        params: &V,
        alignment: Option<&V>,
    ) -> Result<[V; 3], HandlerError> {
        self.poll()?;
        self.imported(params)?;
        self.placed(params)?;
        if member(params, "frame").is_some() {
            return Err(refused(
                "not_available: axes of another frame cannot be used in a project yet; use the axes of the nominal, \
                 without --frame",
            ));
        }
        let plan = match member(params, "plan") {
            Some(V::Str(id))
                if view.entity(&EntityId::new(id)?).is_some_and(|e| e.kind == ContainerKind::Plan.as_str()) =>
            {
                PlanId::parse(id)
            }
            _ => None,
        };
        let who = match self.principal {
            PrincipalKind::Human => Principal::Human,
            PrincipalKind::Agent => Principal::Agent,
            _ => Principal::Script,
        };
        let tool = command.strip_suffix("@1").ok_or_else(invalid)?.replace('.', "_");
        let raw = encoded(params)?;
        let (result, event) = self.with_points(alignment, plan, |state, env| {
            let result = state.invoke_mcp(env, &mut SystemSource, who, &tool, &raw);
            let result = result.map_err(|e| refused(&e.to_string()))?;
            let event = state.journal.pop().ok_or_else(mismatch)?;
            Ok((result, parsed(&event)?))
        })?;
        let outputs = self.point_outputs(&event)?;
        self.poll()?;
        Ok([result, event, outputs])
    }

    /// Runs the event of an operation again. It has to give the same event and the same outputs.
    pub(super) fn replay_points(&mut self, body: &V) -> Result<(), HandlerError> {
        self.poll()?;
        let params = member(body, "params").ok_or_else(mismatch)?;
        self.imported(params)?;
        self.placed(params)?;
        let event = member(body, EVENT).ok_or_else(mismatch)?;
        let raw = encoded(event)?;
        // An evaluation of a version that did not work out sizes has none, and is computed so again.
        let sizes = std::mem::replace(&mut self.project.sizes, sized(event));
        let same = self.with_points(member(body, "alignment"), None, |state, env| {
            Ok(state.replay(env, &raw) == ReplayOutcome::Identical)
        });
        self.project.sizes = sizes;
        let same = same?;
        if same && member(body, "project_outputs") == Some(&self.point_outputs(event)?) {
            Ok(())
        } else {
            Err(differs(body))
        }
    }

    /// The points an event made or evaluated, each with the digest of its definition or its latest result.
    fn point_outputs(&self, event: &V) -> Result<V, HandlerError> {
        let row = |id: &str, digest: V| obj([("element", text(id)), ("digest", digest)]);
        if let Some(V::Arr(made)) = member(event, "created") {
            let one = |e: &V| {
                let c = member(e, "characteristic").ok_or_else(mismatch)?;
                Ok(row(string(c, "id")?, digest(c)?))
            };
            return made.iter().map(one).collect::<Result<_, HandlerError>>().map(V::Arr);
        }
        let Some(V::Arr(points)) = member(event, "points") else { return Err(mismatch()) };
        let one = |p: &V| {
            let id = string(p, "char")?;
            let element = Uuid::parse(id).ok().and_then(|id| self.project.elements.get(&id)).ok_or_else(mismatch)?;
            Ok(row(id, text(element.digest().as_str())))
        };
        points.iter().map(one).collect::<Result<_, HandlerError>>().map(V::Arr)
    }

    /// The frame of the nominal that the points of an evaluation lie on.
    pub(super) fn frame_of_points(&self, params: &V) -> Option<FrameRef> {
        let Some(V::Arr(points)) = member(params, "points") else { return None };
        points.iter().find_map(|p| {
            let V::Str(id) = p else { return None };
            let stored = self.points.get(Branch::Working, &CharId::parse(id)?)?;
            match Point::of(&stored.characteristic().parts().kind)?.source {
                Source::Surface { frame, .. } => Some(frame),
                _ => None,
            }
        })
    }
}

fn parsed(event: &[u8]) -> Result<V, HandlerError> {
    fid_canon::parse_with_limits(event, event.len(), fid_canon::MAX_DEPTH).map_err(|_| mismatch())
}

pub(crate) fn commands(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, fid_scan_cpt::command_defs())
}
