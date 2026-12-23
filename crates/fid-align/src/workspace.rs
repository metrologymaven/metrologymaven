//! Atomic alignment hierarchy edits. The caller supplies the recorded entity
//! observation on creation. CLI, MCP and replay all take the same path.
pub mod adapter;
use crate::{
    adopt::Custody,
    element::{id_value, obj, parse_id, transform_value},
    hier::{check_parent_link as check_parent, compose_to_root, mirror_frame_id, AlignmentHierarchy},
    lineage::Lineage,
    rps_run::Actor,
    Alignment, AlignmentModel, AlignmentStatus, ElementRef, PrincipalKind, ResidualStore, Transform,
};
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_dep::{EdgeIndex, EdgesSet, ElementState, ElementStates};
use fid_geo_frame::{tree::MAX_NAME_BYTES, AuthoredQuantity, Frame, FrameId, FrameKind, FrameTree, Rigid, Unit};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
/// Registry command ID and journal name of the deletion.
const DELETE: &str = "align.delete_alignment@1";
pub(crate) type Fields = BTreeMap<String, V>;
pub(crate) type R<T> = Result<T, EditError>;
#[derive(Debug, Clone, PartialEq)]
pub struct EditError {
    pub code: String,
    pub detail: V,
    /// The detail says in words what is wrong and what helps, so that nothing has to be added to it.
    pub said: bool,
}
impl EditError {
    /// A refusal that `why` explains to a person.
    pub(crate) fn said(code: &str, why: &str) -> Self {
        Self { code: code.into(), detail: text(why), said: true }
    }
    pub(crate) fn new(code: &str) -> Self {
        Self { code: code.into(), detail: V::Null, said: false }
    }
    pub(crate) fn with(code: &str, detail: V) -> Self {
        Self { code: code.into(), detail, said: false }
    }
}
pub(crate) fn invalid() -> EditError {
    EditError::new("invalid_params")
}
pub(crate) fn missing() -> EditError {
    EditError::new("not_found")
}
pub(crate) fn graph<T>(_: T) -> EditError {
    EditError::new("dependency_error")
}
pub(crate) fn text(s: &str) -> V {
    V::Str(s.into())
}
pub(crate) fn string(v: &V) -> R<&str> {
    if let V::Str(s) = v {
        Ok(s)
    } else {
        Err(invalid())
    }
}
pub(crate) fn id(v: &V) -> R<Uuid> {
    parse_id(string(v)?).ok_or_else(invalid)
}
pub(crate) fn optional(v: Option<&V>) -> R<Option<Uuid>> {
    match v {
        None | Some(V::Null) => Ok(None),
        Some(x) => id(x).map(Some),
    }
}
pub(crate) fn field<'a>(o: &'a Fields, k: &str) -> R<&'a V> {
    o.get(k).ok_or_else(invalid)
}
pub(crate) fn arr(v: &V) -> R<&[V]> {
    if let V::Arr(a) = v {
        Ok(a)
    } else {
        Err(invalid())
    }
}
fn ids(v: &V) -> R<BTreeSet<Uuid>> {
    let a = arr(v)?;
    let set: BTreeSet<_> = a.iter().map(id).collect::<R<_>>()?;
    if a.len() != set.len() {
        return Err(invalid());
    }
    Ok(set)
}
fn list(a: impl IntoIterator<Item = Uuid>) -> V {
    V::Arr(a.into_iter().map(|x| id_value(&x)).collect())
}
pub(crate) fn length(v: &V, u: &str) -> R<AuthoredQuantity> {
    let unit = Unit::from_symbol(u).filter(|x| matches!(x, Unit::Length(_))).ok_or_else(invalid)?;
    let s = match v {
        V::Num(x) if x.is_finite() => x.to_string(),
        V::Str(x) => x.clone(),
        // It states its own unit, and `u` is for numbers that do not.
        V::Obj(o) if o.len() == 2 => match (field(o, "value")?, field(o, "unit")?) {
            (V::Obj(_), _) => return Err(invalid()),
            (value, own) => return length(value, string(own)?),
        },
        _ => return Err(invalid()),
    };
    AuthoredQuantity::parse(&s, unit).map_err(|_| {
        let why = "is no number. A length is a plain number, or states its unit as in {\"value\":\"70\",\"unit\":\"mm\"}. For \
                   plain numbers in millimetres give `--unit mm`";
        EditError::said("invalid_params", &format!("\"{}\" {why}", s.chars().take(40).collect::<String>()))
    })
}
/// Refuses a `unit` that is no unit of length, also when the call has no length for it.
pub fn known_unit(params: &V) -> R<()> {
    let V::Obj(p) = params else { return Err(invalid()) };
    let Some(unit) = p.get("unit").map(string).transpose()? else { return Ok(()) };
    if matches!(Unit::from_symbol(unit), Some(Unit::Length(_))) {
        return Ok(());
    }
    Err(EditError::with("unit_unknown", text(&format!("{unit} is no unit of length; use for example mm, m or in"))))
}
/// The commands that take a `unit` for their plain numbers. A host gives them the parameters as entered, because in
/// the normalised ones a length that stated its unit is a plain number in metres.
pub const WITH_UNIT: [&str; 3] = ["align.create_frame@1", crate::rps_run::ITERATIVE, crate::rps_run::VECTOR];
/// The `unit` of a call that has the lengths `values`: metres when it names none. One that no number is left for, and
/// that differs from what the values state, is refused: one of the two is a mistake.
pub(crate) fn unit_for<'a>(p: &'a Fields, values: impl IntoIterator<Item = &'a V>) -> R<&'a str> {
    let Some(unit) = p.get("unit").map(string).transpose()? else { return Ok("m") };
    // Zero is the same in every unit.
    let zero = |v: Option<&V>| match v {
        Some(V::Num(x)) => *x == 0.0,
        Some(V::Str(x)) => x.parse::<f64>().is_ok_and(|x| x == 0.0),
        _ => false,
    };
    let stated = |v: &V| match v {
        V::Obj(o) => o.get("unit") != Some(&text(unit)) && !zero(o.get("value")),
        _ => false,
    };
    let (mut differs, mut plain) = (false, false);
    for v in values {
        differs |= stated(v);
        plain |= !matches!(v, V::Obj(_));
    }
    if differs && !plain {
        let why = format!(
            "every length has its own unit, and it is not the {unit} that `unit` names; leave `unit` out, or give \
             the lengths in {unit}"
        );
        return Err(EditError::with("unit_conflict", text(&why)));
    }
    Ok(unit)
}
pub(crate) fn lengths(v: &V, u: &str, conversions: &mut Vec<V>) -> R<[f64; 3]> {
    let mut t = [0.; 3];
    let a = arr(v)?;
    if a.len() != 3 {
        return Err(invalid());
    }
    for (dest, x) in t.iter_mut().zip(a) {
        let q = length(x, u)?;
        *dest = crate::matrix::unsigned(q.si());
        conversions.push(crate::matrix::ConversionRecord::of(&q));
    }
    Ok(t)
}
const MISMATCH: &str = "replay_mismatch";
/// Whether an entry that was made again is the recorded one. Until 2026-12-23 a call could be made with `-0.0`; the
/// result kept the sign and the parameters in the entry did not, so that no project with such an entry could be read.
/// The two zeros are the same place, so in a result this difference is none. Every other one is.
pub(crate) fn same_entry(own: &[u8], recorded: &[u8]) -> bool {
    if own == recorded {
        return true;
    }
    let (Ok(V::Obj(mut own)), Ok(V::Obj(mut recorded))) = (fid_canon::parse(own), fid_canon::parse(recorded)) else {
        return false;
    };
    let results = (own.remove("result"), recorded.remove("result"));
    own == recorded && matches!(results, (Some(a), Some(b)) if same_but_for_zeros(&a, &b))
}
/// Whether two results differ at most in the sign of zeros: in a number written by its bits, and in the record of a
/// length that was converted.
fn same_but_for_zeros(a: &V, b: &V) -> bool {
    const ZEROS: [&str; 2] = ["0x0000000000000000", "0x8000000000000000"];
    let zero = |o: &Fields| {
        let is = |k: &str, any: [&str; 2]| matches!(o.get(k), Some(V::Str(s)) if any.contains(&s.as_str()));
        o.len() == 3 && is("si_hex", ["0000000000000000", "8000000000000000"])
    };
    match (a, b) {
        (V::Str(x), V::Str(y)) => x == y || [x, y].iter().all(|s| ZEROS.contains(&s.as_str())),
        (V::Arr(x), V::Arr(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_but_for_zeros(x, y)),
        // A number that came as `-0.0` was written as `-0`; a text is the same in both, whatever its spelling.
        (V::Obj(x), V::Obj(y)) if zero(x) && zero(y) => {
            let plain = |o: &Fields| matches!(o.get("text"), Some(V::Str(s)) if s == "0" || s == "-0");
            x.get("unit") == y.get("unit") && (x.get("text") == y.get("text") || (plain(x) && plain(y)))
        }
        (V::Obj(x), V::Obj(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|((k, x), (l, y))| k == l && same_but_for_zeros(x, y))
        }
        _ => a == b,
    }
}

/// Refuses a name that no frame can have.
pub(crate) fn fits_a_frame(name: &str) -> R<()> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES || name.chars().any(char::is_control) {
        let why =
            format!("the name of a frame has 1 to {MAX_NAME_BYTES} bytes and no control character, such as a tab");
        return Err(EditError::said("invalid_name", &why));
    }
    Ok(())
}

pub(crate) fn vector(v: &V) -> R<[f64; 3]> {
    let number = |v: &V| match v {
        V::Num(x) => Ok(*x),
        // As a caller may write a number without a dimension.
        V::Obj(o) if o.len() == 2 && o.get("unit") == Some(&text("1")) => {
            let x = string(field(o, "value")?)?.parse::<f64>().map_err(|_| invalid())?;
            x.is_finite().then_some(x).ok_or_else(invalid)
        }
        _ => Err(invalid()),
    };
    let [x, y, z] = arr(v)? else { return Err(invalid()) };
    Ok([number(x)?, number(y)?, number(z)?])
}
#[derive(Clone, Debug)]
pub struct NamedFrame {
    pub frame: Frame,
    pub source: Option<ElementRef>,
    /// What was doubtful about the alignments behind it when the last of them was deleted.
    pub doubt: Doubt,
    /// Who made it, as the journal says. `None` in projects of earlier versions, which did not record it.
    pub creator: Option<(String, PrincipalKind)>,
}
/// Why the place of a frame must not be used, or only as a rough one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Doubt {
    /// The status of an alignment behind it that is not `ok`.
    pub status: Option<AlignmentStatus>,
    pub coarse: bool,
    pub poor_fit: bool,
    /// See [`crate::OLD_321_ORIGIN`].
    pub old_origin: bool,
}
impl Doubt {
    fn and(self, other: Doubt) -> Doubt {
        Doubt {
            status: self.status.or(other.status),
            coarse: self.coarse || other.coarse,
            poor_fit: self.poor_fit || other.poor_fit,
            old_origin: self.old_origin || other.old_origin,
        }
    }
}
#[derive(Clone, Debug)]
pub struct AlignmentGroup {
    pub id: Uuid,
    pub name: String,
    pub members: Vec<Uuid>,
    pub alignment: Option<Uuid>,
    pub membership_digest: Digest,
}
#[derive(Clone, Debug)]
pub struct MeasuredCloud {
    pub frame: FrameId,
    pub points: Vec<[f64; 3]>,
}
/// State owned by a project transaction. Results owned by other domains use
/// the same edge/state indexes and are returned as tombstones on cascade.
#[derive(Clone, Default)]
pub struct Workspace {
    pub model: AlignmentModel,
    pub edges: EdgeIndex,
    pub states: ElementStates,
    pub reports: ResidualStore,
    pub clouds: BTreeMap<Uuid, MeasuredCloud>,
    frames: BTreeMap<Uuid, NamedFrame>,
    groups: BTreeMap<Uuid, AlignmentGroup>,
    pub(crate) active: Option<Uuid>,
    /// Who chose it.
    pub(crate) active_by: Option<crate::adopt::Change>,
    pub(crate) journal: Vec<Vec<u8>>,
    pub(crate) runs: BTreeMap<Uuid, (String, Fields, V)>,
    pub(crate) recipes: BTreeMap<Uuid, crate::runs::Recipe>,
    pub(crate) names: BTreeMap<Uuid, String>,
    /// The doubts of the runs that were judged; a run of an earlier version is not there.
    pub(crate) judged: BTreeMap<Uuid, Vec<V>>,
    /// Every run there was, also of alignments that are deleted.
    pub(crate) past: BTreeMap<Uuid, crate::statement::Past>,
    pub(crate) definitions: BTreeMap<String, crate::library::AlignmentDefinition>,
    /// The definition an alignment was recalled from, `{name, digest}`.
    pub(crate) recalled: BTreeMap<Uuid, V>,
    /// Alignments that a rough one placed which is deleted since: `coarse`, `poor_fit` and `old_origin` only.
    pub(crate) rough: BTreeMap<Uuid, Doubt>,
    /// The parent a deletion moved an alignment to. Its place stayed, so that parent has no part in it.
    pub(crate) lifted: BTreeMap<Uuid, Option<Uuid>>,
    pub(crate) custody: BTreeMap<Uuid, Custody>,
    pub(crate) lineage: Lineage,
    /// Results that were evaluated without an alignment after they had one, with that and the state they had.
    /// Until 2026-12-23 they stayed its dependents, and entries of that time say so.
    released: BTreeMap<Uuid, (Uuid, ElementState)>,
}
impl Workspace {
    pub fn journal(&self) -> &[Vec<u8>] {
        &self.journal
    }
    pub fn frame(&self, key: Uuid) -> Option<&NamedFrame> {
        self.frames.get(&key)
    }
    /// The named frames by ID.
    pub fn frames(&self) -> impl Iterator<Item = (&Uuid, &NamedFrame)> {
        self.frames.iter()
    }
    /// Every group with its ID.
    pub fn groups(&self) -> impl Iterator<Item = (&Uuid, &AlignmentGroup)> {
        self.groups.iter()
    }
    pub fn group(&self, key: Uuid) -> Option<&AlignmentGroup> {
        self.groups.get(&key)
    }
    /// A frame with all frames and alignments above it and the alignments they were taken from.
    pub(crate) fn behind(&self, key: Uuid) -> BTreeSet<Uuid> {
        let (mut next, mut seen) = (vec![key], BTreeSet::new());
        while let Some(k) = next.pop() {
            if !seen.insert(k) || self.model.get(&k).is_some() {
                continue;
            }
            next.extend(self.edges.inputs_of(&k).into_iter().flatten().copied());
            next.extend(self.frame(k).and_then(|f| f.source.as_ref()).map(|s| s.id));
        }
        seen
    }
    /// The alignments and frames that the frame `key` stands on now, by ID.
    pub fn behind_frame(&self, key: Uuid) -> BTreeSet<Uuid> {
        self.behind(key)
    }
    /// What is doubtful about the place of a frame: of every alignment it stands on now, and of those that
    /// are deleted since.
    pub fn frame_doubt(&self, key: Uuid) -> Doubt {
        self.behind(key).into_iter().fold(Doubt::default(), |out, above| out.and(self.own_doubt(above)))
    }
    /// What an alignment, or a frame that lost one, adds to the doubt about what stands on it.
    fn own_doubt(&self, key: Uuid) -> Doubt {
        let Some(a) = self.model.get(&key) else { return self.frame(key).map_or_else(Doubt::default, |f| f.doubt) };
        let status = Some(a.status()).filter(|s| *s != AlignmentStatus::Ok);
        Doubt {
            status,
            coarse: self.is_coarse(key),
            poor_fit: self.is_poor_fit(key),
            old_origin: self.has_old_origin(key),
        }
    }
    /// The elements that the place of `key`, an alignment or a frame, was found from. A parent counts where
    /// it has a part in the place.
    pub fn data_behind(&self, key: Uuid) -> Vec<ElementRef> {
        let mut out: Vec<ElementRef> = Vec::new();
        for k in self.behind(key).into_iter().flat_map(|k| self.what_places(k)) {
            let Some(a) = self.model.get(&k) else { continue };
            out.extend(a.inputs().iter().filter(|r| self.model.get(&r.id).is_none()));
        }
        out.sort_by_key(|r| r.id);
        out.dedup_by_key(|r| r.id);
        out
    }
    /// Registers a result of another domain that was evaluated in `on`, an alignment or a frame: it is a
    /// dependent then, which a deletion lists and a change marks.
    pub fn add_result(&mut self, result: Uuid, on: Uuid) -> R<()> {
        if self.model.get(&on).is_none() && !self.frames.contains_key(&on) {
            return Ok(());
        }
        let from = self.contents_of(on);
        self.lineage.take(result, from);
        if let Some((_, state)) = self.released.remove(&result) {
            self.states.insert(result, state);
        }
        self.set_edges(result, [on])
    }
    /// Takes a result that was evaluated again without an alignment off the one it had. It is no dependent any
    /// more; an entry that still counted it as one can be replayed all the same.
    pub fn release_result(&mut self, result: Uuid) -> R<()> {
        let on = self.edges.inputs_of(&result).and_then(BTreeSet::first).copied();
        let had = on.zip(self.states.get(&result));
        if had.is_some() {
            self.remove_result(result)?;
        }
        if let Some(had) = had.filter(|_| !self.edges.contains(&result)) {
            self.released.insert(result, had);
        }
        Ok(())
    }
    /// Forgets a result that was registered by [`Workspace::add_result`] and is deleted; anything else is
    /// left as it is.
    pub fn remove_result(&mut self, result: Uuid) -> R<()> {
        self.released.remove(&result);
        let own = self.model.get(&result).is_some()
            || self.frames.contains_key(&result)
            || self.groups.contains_key(&result)
            || self.edges.inputs_of(&result).is_none_or(BTreeSet::is_empty);
        if !own && self.edges.remove_leaf(&result).map_err(graph)? {
            self.states.remove(&result);
            self.lineage.forget(result);
        }
        Ok(())
    }
    pub fn source_changed(&self, key: Uuid) -> R<bool> {
        let f = self.frame(key).ok_or_else(missing)?;
        Ok(f.source.as_ref().is_some_and(|s| self.model.get(&s.id).is_none_or(|a| a.digest() != s.digest)))
    }
    pub fn tree(&self) -> R<FrameTree> {
        let h = AlignmentHierarchy::from_model(&self.model).map_err(|e| EditError::new(e.code()))?;
        FrameTree::from_frames(
            h.frame_tree().frames().cloned().chain(self.frames.values().map(|f| f.frame.clone())).collect(),
        )
        .map_err(|_| EditError::new("invalid_frame"))
    }
    pub fn placement(&self, member: Uuid) -> R<Transform> {
        if !self.clouds.contains_key(&member) {
            return Err(missing());
        }
        self.groups
            .values()
            .find(|g| g.members.binary_search(&member).is_ok())
            .and_then(|g| g.alignment)
            .map(|a| compose_to_root(&self.model, a).map_err(|e| EditError::new(e.code())))
            .unwrap_or(Ok(Transform::IDENTITY))
    }
    pub fn solver_input(&self, key: Uuid) -> R<(ElementRef, Vec<[f64; 3]>)> {
        let g = self.group(key).ok_or_else(missing)?;
        let mut points = Vec::new();
        for m in &g.members {
            points.extend_from_slice(&self.clouds.get(m).ok_or_else(missing)?.points)
        }
        Ok((ElementRef { id: key, digest: g.membership_digest }, points))
    }
    pub fn update_transform(&mut self, key: Uuid, t: Transform) -> R<()> {
        let mut h = AlignmentHierarchy::from_model(&self.model).map_err(|e| EditError::new(e.code()))?;
        crate::hier::update_alignment_transform(&mut self.model, &mut h, &self.edges, &mut self.states, key, t)
            .map_err(|e| EditError::new(e.code()))?;
        Ok(())
    }
    /// An error, including a failed replay digest comparison, publishes no state.
    pub fn execute(&mut self, command: &str, entity: Option<Uuid>, params: &V) -> R<V> {
        self.execute_by(command, entity, params, None, &BTreeSet::new())
    }
    /// The alignments that are outdated now.
    pub fn outdated(&self) -> BTreeSet<Uuid> {
        self.model.iter().filter(|a| a.status() == AlignmentStatus::Outdated).map(Alignment::id).collect()
    }
    /// [`Workspace::execute`] for a caller, who is recorded with it. The
    /// alignments in `outdated` do not stand any more because an input changed. No event says that, so a
    /// deletion names those it deletes: what was made from them has to know.
    pub fn execute_by(
        &mut self,
        command: &str,
        entity: Option<Uuid>,
        params: &V,
        actor: Option<&Actor<'_>>,
        outdated: &BTreeSet<Uuid>,
    ) -> R<V> {
        let V::Obj(p) = params else { return Err(invalid()) };
        let mut stage = self.clone();
        let creating = matches!(command, "align.create_frame@1" | "align.create_group@1");
        if creating != entity.is_some() {
            return Err(invalid());
        }
        if let Some(k) = entity {
            if parse_id(&k.to_string()).is_none() || stage.edges.contains(&k) || stage.model.get(&k).is_some() {
                return Err(EditError::new("id_collision"));
            }
        }
        let result = match command {
            "align.create_frame@1" => stage.create_frame(entity.ok_or_else(invalid)?, p, actor)?,
            "align.create_group@1" | "align.edit_group@1" => stage.modify_group(entity, p)?,
            DELETE => stage.delete(p, actor, outdated)?,
            crate::SET_PARENT => stage.set_parent(params, actor)?,
            crate::active::SET_ACTIVE => stage.set_active(p, actor)?,
            _ => return Err(invalid()),
        };
        stage.record(command, entity, params, &result, actor)?;
        *self = stage;
        Ok(result)
    }
    pub(crate) fn record(
        &mut self,
        command: &str,
        entity: Option<Uuid>,
        params: &V,
        result: &V,
        actor: Option<&Actor<'_>>,
    ) -> R<()> {
        let mut event = Fields::from([
            ("command".to_string(), text(command)),
            ("entity".into(), entity.as_ref().map_or(V::Null, id_value)),
            ("params".into(), params.clone()),
            ("result".into(), result.clone()),
        ]);
        event.extend(actor.map(|a| ("actor".to_string(), V::Obj(a.members().into_iter().collect()))));
        self.journal.push(to_canonical_bytes(&V::Obj(event)).map_err(graph)?);
        Ok(())
    }
    pub fn replay(&mut self, event: &[u8]) -> R<V> {
        match self.replay_entry(event) {
            Err(e) if e.code == MISMATCH && !self.released.is_empty() => {
                // As it was made then, with every released result still a dependent. It has to match as exactly.
                let mut then = self.clone();
                let released: Vec<_> = self.released.iter().map(|(result, (on, _))| (*result, *on)).collect();
                for &(result, on) in &released {
                    then.add_result(result, on)?;
                }
                let result = then.replay_entry(event)?;
                for (released, _) in released {
                    then.release_result(released)?;
                }
                *self = then;
                Ok(result)
            }
            done => done,
        }
    }
    fn replay_entry(&mut self, event: &[u8]) -> R<V> {
        let V::Obj(o) = fid_canon::parse(event).map_err(graph)? else { return Err(invalid()) };
        if matches!(string(field(&o, "command")?)?, crate::library::SAVE_ALIGNMENT | crate::library::RECALL_ALIGNMENT) {
            return self.replay_library(event, &o);
        }
        let outdated = match field(&o, "result")? {
            V::Obj(r) => r.get("outdated").map(ids).transpose()?.unwrap_or_default(),
            _ => BTreeSet::new(),
        };
        let actor = crate::adopt::actor_of(&o)?;
        let mut stage = self.clone();
        let (command, params) = (string(field(&o, "command")?)?, field(&o, "params")?);
        let result = if command == crate::ADOPT_ALIGNMENT {
            let V::Obj(result) = field(&o, "result")? else { return Err(invalid()) };
            stage.replay_adoption(params, &actor.ok_or_else(invalid)?, string(field(result, "adopted_at")?)?, event)?
        } else {
            stage.execute_by(command, optional(o.get("entity"))?, params, actor.as_ref(), &outdated)?
        };
        if !stage.journal.last().is_some_and(|own| same_entry(own, event)) {
            return Err(EditError::new(MISMATCH));
        }
        *self = stage;
        Ok(result)
    }
    fn set_edges(&mut self, key: Uuid, inputs: impl IntoIterator<Item = Uuid>) -> R<()> {
        let set = EdgesSet::from_set(key, &inputs.into_iter().collect()).map_err(graph)?;
        self.edges.apply(&[set]).map_err(graph)?;
        if self.states.get(&key).is_none() {
            self.states.insert(key, ElementState::Current);
        }
        Ok(())
    }
    fn replace_dependency(&mut self, key: Uuid, remove: Option<Uuid>, add: Option<Uuid>) -> R<()> {
        let mut inputs = self.edges.inputs_of(&key).cloned().unwrap_or_default();
        if let Some(d) = remove {
            inputs.remove(&d);
        }
        inputs.extend(add);
        self.set_edges(key, inputs)
    }
    fn create_frame(&mut self, key: Uuid, p: &Fields, actor: Option<&Actor<'_>>) -> R<V> {
        let name = string(field(p, "name")?)?;
        fits_a_frame(name)?;
        let mut tree = self.tree()?;
        if tree.find_by_name(name).is_some() {
            return Err(EditError::new("frame_name_exists"));
        }
        let alignment = optional(p.get("parent_alignment"))?;
        let frame = optional(p.get("parent_frame"))?;
        if alignment.is_some() && frame.is_some() {
            return Err(invalid());
        }
        let owner = alignment.or(frame);
        if owner == Some(key) {
            return Err(EditError::new("hierarchy_cycle"));
        }
        if frame.is_some_and(|f| !self.frames.contains_key(&f)) {
            return Err(missing());
        }
        check_parent(&self.model, key, alignment).map_err(|e| EditError::new(e.code()))?;
        let parent = owner.map(mirror_frame_id).unwrap_or(tree.world());
        if tree.get(parent).is_none() {
            return Err(missing());
        }
        let mut conversions = Vec::new();
        let (local, source) = match string(field(p, "mode")?)? {
            "nested" => {
                if p.contains_key("source") {
                    return Err(invalid());
                }
                let t = match p.get("translate") {
                    None => [0.; 3],
                    Some(v) => lengths(v, unit_for(p, arr(v)?)?, &mut conversions)?,
                };
                let rotation = match p.get("rotation") {
                    None => Transform::IDENTITY.rotation(),
                    Some(v) => {
                        let [a, b, c] = arr(v)? else { return Err(invalid()) };
                        [vector(a)?, vector(b)?, vector(c)?]
                    }
                };
                (Transform::Rigid(Rigid::new(rotation, t).map_err(|_| EditError::new("invalid_frame"))?), None)
            }
            "from_alignment" => {
                if p.contains_key("translate") || p.contains_key("rotation") {
                    return Err(invalid());
                }
                let source = id(field(p, "source")?)?;
                let digest = self.model.get(&source).ok_or_else(missing)?.digest();
                let t = compose_to_root(&self.model, source).map_err(|e| EditError::new(e.code()))?;
                let rel = tree.resolve(tree.world(), parent).map_err(graph)?.compose(&t).map_err(graph)?;
                (rel, Some(ElementRef { id: source, digest }))
            }
            _ => return Err(invalid()),
        };
        let f = Frame {
            id: mirror_frame_id(key),
            name: name.into(),
            kind: FrameKind::User,
            parent: Some(parent),
            to_parent: local,
        };
        tree.insert(f.clone()).map_err(|_| EditError::new("invalid_frame"))?;
        // A snapshot has what the source was then, whatever becomes of that. Its transform is relative to the
        // owner, so that it has what that was then as well.
        let mut behind = BTreeSet::new();
        for k in source.iter().map(|s| s.id).chain(owner.filter(|_| source.is_some())) {
            behind.extend(self.contents_of(k));
        }
        self.lineage.take(key, behind.iter().copied());
        self.set_edges(key, owner)?;
        self.remember_frame(key, source.iter().map(|s| s.id).chain(owner));
        let creator = actor.map(|a| (a.principal.to_string(), a.kind));
        if let Some(a) = actor {
            self.custody.insert(key, Custody { session: a.session, ..Default::default() });
        }
        self.frames.insert(key, NamedFrame { frame: f, source, doubt: Doubt::default(), creator });
        let made = obj([
            ("id", id_value(&key)),
            ("transform", transform_value(&local)),
            ("conversions", V::Arr(conversions)),
            ("source", source.as_ref().map_or(V::Null, ElementRef::to_value)),
            ("source_changed", V::Bool(false)),
        ]);
        let content = obj([("made", made.clone()), ("owner", owner.as_ref().map_or(V::Null, id_value))]);
        self.frame_made(key, crate::runs::value_digest(&content)?, behind);
        Ok(made)
    }

    pub(crate) fn invalidate(&mut self, key: Uuid) -> R<()> {
        let nodes = self.edges.transitive_dependents(&key).map_err(graph)?;
        for (on, state) in self.released.values_mut() {
            if (*on == key || nodes.contains(on)) && fid_dep::is_markable(*state) {
                *state = ElementState::Outdated;
            }
        }
        for node in nodes {
            if self.states.get(&node).is_some_and(fid_dep::is_markable) {
                self.states.insert(node, ElementState::Outdated);
            }
            if let Some(a) = self.model.get(&node) {
                let updated = a.with_status(AlignmentStatus::Outdated, None).map_err(graph)?;
                self.model.replace_alignment(updated).map_err(graph)?;
            }
        }
        Ok(())
    }
    fn modify_group(&mut self, entity: Option<Uuid>, p: &Fields) -> R<V> {
        let (key, name, members, alignment, old) = if let Some(k) = entity {
            (
                k,
                string(field(p, "name")?)?.to_owned(),
                ids(field(p, "members")?)?,
                optional(p.get("alignment"))?,
                Vec::new(),
            )
        } else {
            let key = id(field(p, "group")?)?;
            let mut g = self.group(key).cloned().ok_or_else(missing)?;
            if p.len() != 2 {
                return Err(invalid());
            }
            let mut set: BTreeSet<_> = g.members.iter().copied().collect();
            if let Some(a) = p.get("add") {
                set.extend(ids(a)?);
            } else if let Some(r) = p.get("remove") {
                for x in ids(r)? {
                    if !set.remove(&x) {
                        return Err(missing());
                    }
                }
            } else if let Some(a) = p.get("set_alignment") {
                g.alignment = optional(Some(a))?;
            } else if let Some(n) = p.get("rename") {
                g.name = string(n)?.into();
            } else {
                return Err(invalid());
            }
            (key, g.name, set, g.alignment, g.members)
        };
        if name.trim().is_empty() || name.len() > 256 {
            return Err(invalid());
        }
        if members.is_empty() {
            return Err(EditError::new("empty_group"));
        }
        if alignment.is_some_and(|a| self.model.get(&a).is_none()) {
            return Err(missing());
        }
        let mut frame = None;
        for m in &members {
            if let Some(other) = self.groups.values().find(|g| g.id != key && g.members.binary_search(m).is_ok()) {
                return Err(EditError::with(
                    "element_in_other_group",
                    obj([("element", id_value(m)), ("group", id_value(&other.id))]),
                ));
            }
            let cloud = self.clouds.get(m).ok_or_else(missing)?;
            if frame.replace(cloud.frame).is_some_and(|f| f != cloud.frame) {
                return Err(EditError::new("frame_mismatch"));
            }
        }
        let ordered = list(members.iter().copied());
        let membership_digest = Digest::from_bytes(fid_canon::digest(&ordered).map_err(graph)?.0);
        if entity.is_none() {
            self.invalidate(key)?;
        }
        self.set_edges(key, alignment)?;
        for m in old {
            if !members.contains(&m) {
                self.replace_dependency(m, Some(key), None)?;
            }
        }
        for &m in &members {
            self.replace_dependency(m, None, Some(key))?;
        }
        self.invalidate(key)?;
        self.groups.insert(
            key,
            AlignmentGroup {
                id: key,
                name: name.clone(),
                members: members.into_iter().collect(),
                alignment,
                membership_digest,
            },
        );
        self.states.insert(key, ElementState::Current);
        Ok(obj([
            ("id", id_value(&key)),
            ("name", text(&name)),
            ("members", ordered),
            ("alignment", alignment.as_ref().map_or(V::Null, id_value)),
            ("membership_digest", text(membership_digest.as_str())),
        ]))
    }
    fn set_parent(&mut self, params: &V, actor: Option<&Actor<'_>>) -> R<V> {
        let failed = |e: crate::HierError| EditError::with(e.code(), text(&e.to_string()));
        let params = crate::SetParentParams::from_value(params).map_err(failed)?;
        let mut hier = AlignmentHierarchy::from_model(&self.model).map_err(failed)?;
        let before = self.model.get(&params.alignment).map(Alignment::digest);
        let commit = crate::set_parent(&mut self.model, &mut hier, &mut self.edges, &mut self.states, &params);
        let commit = commit.map_err(failed)?;
        self.changed(params.alignment, actor, before.ok_or_else(missing)?, None)?;
        self.remember_move(params.alignment);
        Ok(commit.result.to_value())
    }
    fn delete(&mut self, p: &Fields, actor: Option<&Actor<'_>>, outdated: &BTreeSet<Uuid>) -> R<V> {
        let key = id(field(p, "alignment")?)?;
        let a = self.model.get(&key).cloned().ok_or_else(missing)?;
        let mode = p.get("mode").map(string).transpose()?.unwrap_or("reject");
        if !matches!(mode, "reject" | "cascade" | "re_parent") {
            return Err(invalid());
        }
        // What stays has to know afterwards what it was made from.
        let frames: Vec<_> = self.frames.keys().map(|f| (*f, self.behind(*f))).collect();
        let doubts: BTreeMap<_, _> = frames
            .iter()
            .flat_map(|(_, behind)| behind)
            .map(|k| {
                let late = outdated.contains(k).then_some(AlignmentStatus::Outdated);
                (*k, self.own_doubt(*k).and(Doubt { status: late, ..Doubt::default() }))
            })
            .collect();
        let marks = |ws: &Self, k: Uuid| Doubt {
            status: None,
            coarse: ws.is_coarse(k),
            poor_fit: ws.is_poor_fit(k),
            old_origin: ws.has_old_origin(k),
        };
        let rough: Vec<_> = self.model.iter().map(|a| (a.id(), marks(self, a.id()))).collect();
        let direct = self.edges.dependents(&key).map_err(graph)?;
        if mode == "reject" && !direct.is_empty() {
            return Err(EditError::with(
                "has_dependents",
                obj([("ids", list(direct.iter().take(100).copied())), ("total", V::Num(direct.len() as f64))]),
            ));
        }
        let mut deleted = BTreeSet::from([key]);
        let mut cleared = BTreeSet::new();
        let mut moved = BTreeSet::new();
        if mode == "cascade" {
            // Groups are links, not owned data. Their members survive. Invalidate
            // results reached through them before detaching those links.
            let mut queue = vec![key];
            while let Some(parent) = queue.pop() {
                for d in self.edges.dependents(&parent).map_err(graph)? {
                    if self.groups.contains_key(&d) {
                        cleared.insert(d);
                        continue;
                    }
                    if self.frames.get(&d).is_some_and(|v| v.source.is_some()) {
                        let from = self.contents_of(d);
                        self.lineage.take(d, from.iter().copied());
                        self.frame_moved(d, from)?;
                        let tree = self.tree()?;
                        let world = tree.resolve(mirror_frame_id(d), tree.world()).map_err(graph)?;
                        let frame = &mut self.frames.get_mut(&d).ok_or_else(missing)?.frame;
                        frame.parent = Some(tree.world());
                        frame.to_parent = world;
                        self.replace_dependency(d, Some(parent), None)?;
                        moved.insert(d);
                        continue;
                    }
                    if deleted.insert(d) {
                        queue.push(d);
                    }
                }
            }
        } else if mode == "re_parent" {
            let parent = a.parent().copied();
            let mut contents = BTreeMap::new();
            for d in direct {
                if self.groups.contains_key(&d) {
                    cleared.insert(d);
                    continue;
                }
                if let Some(child) = self.model.get(&d).cloned().filter(|c| c.parent().is_some_and(|b| b.id == key)) {
                    let before = child.digest();
                    let transform = a.transform().compose(child.transform()).map_err(graph)?;
                    let child = child
                        .with_parent(parent, AlignmentStatus::Outdated)
                        .map_err(graph)?
                        .with_transform(transform)
                        .map_err(graph)?;
                    contents.insert(d, before);
                    if !self.was_moved(d) {
                        self.lifted.insert(d, parent.map(|p| p.id));
                    }
                    self.remember_lift(d);
                    self.model.replace_alignment(child).map_err(graph)?;
                    moved.insert(d);
                } else if let Some(f) = self.frames.get_mut(&d) {
                    f.frame.to_parent = a.transform().compose(&f.frame.to_parent).map_err(graph)?;
                    f.frame.parent = Some(parent.map_or(FrameId::WORLD, |v| mirror_frame_id(v.id)));
                    self.lineage.take(d, [(key, a.digest())]);
                    self.frame_moved(d, BTreeSet::from([(key, a.digest())]))?;
                    moved.insert(d);
                } else {
                    self.states.insert(d, ElementState::Outdated);
                }
                self.replace_dependency(d, Some(key), parent.filter(|_| moved.contains(&d)).map(|x| x.id))?;
            }
            // As every other result that was evaluated in it.
            self.released.values_mut().filter(|(on, _)| *on == key).for_each(|r| r.1 = ElementState::Outdated);
            // A moved alignment is outdated, and so is all that was evaluated or placed in it.
            for d in moved.iter().copied().filter(|d| self.model.get(d).is_some()).collect::<Vec<_>>() {
                self.states.insert(d, ElementState::Outdated);
                self.invalidate(d)?;
                if let Some(before) = contents.get(&d) {
                    self.changed(d, actor, *before, Some((key, a.digest())))?;
                }
            }
        }
        for g in &cleared {
            self.invalidate(*g)?;
            self.groups.get_mut(g).ok_or_else(missing)?.alignment = None;
            self.set_edges(*g, [])?;
        }
        // Strip incoming edges as one batch, then remove leaves. The external
        // state store is rebuilt without deleted IDs, preserving all other states.
        let empty = deleted.iter().map(|k| EdgesSet::new(*k, vec![])).collect::<Result<Vec<_>, _>>().map_err(graph)?;
        self.edges.apply(&empty).map_err(graph)?;
        let mut kept = ElementStates::new();
        for (k, state) in self.states.iter() {
            if !deleted.contains(k) {
                kept.insert(*k, *state);
            }
        }
        self.states = kept;
        for &d in deleted.iter().filter(|&&x| x != key).chain(std::iter::once(&key)) {
            self.edges.remove_leaf(&d).map_err(graph)?;
            if self.frames.remove(&d).is_some() {
                self.frame_gone(d);
                self.custody.remove(&d);
            }
            if let Some(x) = self.model.get(&d) {
                let report = x.report().id;
                self.model.remove(&d);
                self.runs.remove(&d);
                self.names.remove(&d);
                self.recipes.remove(&d);
                self.recalled.remove(&d);
                self.custody.remove(&d);
                if self.active == Some(d) {
                    self.active = None;
                }
                if !self.model.iter().any(|a| a.report().id == report) {
                    self.reports.remove(&report);
                }
            }
        }
        // A frame keeps the doubt of what is gone. Of what is still there it asks again each time.
        for (f, behind) in frames {
            if let Some(frame) = self.frames.get_mut(&f) {
                let gone = behind.intersection(&deleted).filter_map(|k| doubts.get(k));
                frame.doubt = gone.fold(frame.doubt, |all, d| all.and(*d));
            }
        }
        self.rough.retain(|k, _| !deleted.contains(k));
        self.lifted.retain(|k, _| !deleted.contains(k));
        for (k, before) in rough {
            if self.model.get(&k).is_some() && marks(self, k) != before {
                let kept = self.rough.entry(k).or_default();
                *kept = kept.and(before);
            }
        }
        self.tree()?;
        let late = list(outdated.intersection(&deleted).copied());
        let mut result = obj([("deleted", list(deleted)), ("cleared", list(cleared)), ("moved", list(moved))]);
        if let (V::Obj(o), false) = (&mut result, late == V::Arr(Vec::new())) {
            o.insert("outdated".into(), late);
        }
        Ok(result)
    }
}
pub fn command_defs() -> Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    use fid_registry::{CommandDef, DefError};
    let V::Arr(defs) = fid_canon::parse(include_bytes!("workspace.json")).map_err(|_| DefError::Json("align"))? else {
        return Err(DefError::Json("align"));
    };
    let mut defs = defs.into_iter().map(CommandDef::from_value).collect::<Result<Vec<_>, _>>()?;
    defs.extend(crate::runs::command_defs()?);
    Ok(defs.into_iter().map(fid_registry::say_units).collect())
}
