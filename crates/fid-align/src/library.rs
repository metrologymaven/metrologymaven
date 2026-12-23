//! The alignment library of a project (spec node `ALN.MODEL.LIB`): `align.save_alignment@1` keeps how an
//! alignment was made under a name, `align.recall_alignment@1` does the same again with the elements that
//! are there now.
//!
//! A definition holds the command, its algorithm and version, the parameters in SI units and one
//! [`Selector`] for each element the parameters name. It holds nothing measured: a parameter that points
//! into the data of one element by index is refused (`index_selection`), because the same index means
//! another point on the next part. The literals as they were typed stay in the journal entry of the source
//! alignment, which the definition names.
//!
//! A recall journals what the direct command would journal and then one event that ties the new alignment
//! to the definition. [`Workspace::recalled_from`] and `align.get_alignment@1` read that link.

use crate::{
    element::{id_value, obj, parse_id},
    rps_run::{self, Actor, Sources, ITERATIVE, VECTOR},
    runs::{self, value_digest},
    workspace::{arr, field, graph, id, invalid, missing, optional, string, text, EditError, Fields, Workspace, R},
};
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::BTreeMap;

/// Registry command ID and journal name of the save.
pub const SAVE_ALIGNMENT: &str = "align.save_alignment@1";
/// Registry command ID and journal name of the recall.
pub const RECALL_ALIGNMENT: &str = "align.recall_alignment@1";

/// The parameters of the alignment commands that name an element of the project, sorted.
pub const ELEMENT_PARAMS: [&str; 10] =
    ["at_element", "element", "measured", "mesh", "nominal", "point", "primary", "reference", "secondary", "tertiary"];
/// The parameters whose numbers count the points, the faces or the candidates of one element.
const INDEX_PARAMS: [&str; 7] =
    ["candidate_index", "index", "measured_selection", "reference_selection", "roi", "set", "weights"];
/// The role of the parent in [`selector_unresolved`](Workspace::plan_recall).
const PARENT: &str = "parent";
const ROOT: &str = "root";

/// How a definition finds an element again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selector {
    /// The one element with this name and type that has a value now.
    Named { name: String, kind: String },
    /// An element without a name, by its ID.
    Id(Uuid),
}

impl Selector {
    fn to_value(&self) -> V {
        match self {
            Selector::Named { name, kind } => obj([("name", text(name)), ("type", text(kind))]),
            Selector::Id(key) => obj([("id", id_value(key))]),
        }
    }
    fn from_value(v: &V) -> R<Selector> {
        let V::Obj(o) = v else { return Err(invalid()) };
        match o.get("id") {
            Some(key) => id(key).map(Selector::Id),
            None => {
                Ok(Selector::Named { name: string(field(o, "name")?)?.into(), kind: string(field(o, "type")?)?.into() })
            }
        }
    }
    /// What a person calls the element.
    fn label(&self) -> String {
        match self {
            Selector::Named { name, .. } => name.clone(),
            Selector::Id(key) => key.to_string(),
        }
    }
}

/// A saved way to align.
#[derive(Clone, Debug, PartialEq)]
pub struct AlignmentDefinition {
    pub name: String,
    pub command: String,
    pub algorithm: String,
    /// The SI parameters without the parent; an element is `null` here and has an entry in `inputs`.
    params: V,
    /// The place in the parameters, such as `primary` or `pairs[0].measured`, and what belongs there.
    pub inputs: Vec<(String, Selector)>,
    /// The definition of the parent alignment, `None` for one in the root.
    pub parent: Option<String>,
    /// The alignment it was taken from, and its digest at that time.
    pub source: Uuid,
    pub source_digest: Digest,
    pub digest: Digest,
}

impl AlignmentDefinition {
    fn content(&self) -> V {
        let inputs = self.inputs.iter().map(|(r, s)| obj([("role", text(r)), ("selector", s.to_value())])).collect();
        obj([
            ("name", text(&self.name)),
            ("command", text(&self.command)),
            ("algorithm", text(&self.algorithm)),
            ("params", self.params.clone()),
            ("inputs", V::Arr(inputs)),
            ("parent", text(self.parent.as_deref().unwrap_or(ROOT))),
            ("source", id_value(&self.source)),
            ("source_digest", text(self.source_digest.as_str())),
        ])
    }
    /// The definition as it is kept, with its digest.
    pub fn to_value(&self) -> V {
        let mut v = self.content();
        if let V::Obj(o) = &mut v {
            o.insert("digest".into(), text(self.digest.as_str()));
        }
        v
    }
    fn from_value(v: &V) -> R<AlignmentDefinition> {
        let V::Obj(o) = v else { return Err(invalid()) };
        let word = |k: &str| string(field(o, k)?).map(str::to_string);
        let digest = |k: &str| Digest::parse(string(field(o, k)?)?).map_err(|_| invalid());
        let input = |v: &V| {
            let V::Obj(o) = v else { return Err(invalid()) };
            Ok((string(field(o, "role")?)?.to_string(), Selector::from_value(field(o, "selector")?)?))
        };
        let out = AlignmentDefinition {
            name: word("name")?,
            command: word("command")?,
            algorithm: word("algorithm")?,
            params: field(o, "params")?.clone(),
            inputs: arr(field(o, "inputs")?)?.iter().map(input).collect::<R<_>>()?,
            parent: Some(word("parent")?).filter(|p| p != ROOT),
            source: id(field(o, "source")?)?,
            source_digest: digest("source_digest")?,
            digest: digest("digest")?,
        };
        if value_digest(&out.content())? != out.digest || out.to_value() != *v {
            return Err(EditError::new("replay_mismatch"));
        }
        Ok(out)
    }
    fn link(&self) -> V {
        obj([("name", text(&self.name)), ("digest", text(self.digest.as_str()))])
    }
}

/// A recall whose elements are found, ready to run.
#[derive(Clone, Debug)]
pub struct Recall {
    /// The command to run, and its parameters with the elements in place.
    pub command: String,
    pub params: V,
    asked: V,
    algorithm: String,
    link: V,
}

fn valid_name(name: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-');
    (1..=128).contains(&name.len()) && name.bytes().all(ok) && name != ROOT
}

/// Calls `found` with the role and the value of every element that `v` names.
fn each_element(v: &mut V, role: &str, found: &mut dyn FnMut(&str, &mut V) -> R<()>) -> R<()> {
    match v {
        V::Obj(o) => {
            for (k, v) in o.iter_mut() {
                let role = if role.is_empty() { k.clone() } else { format!("{role}.{k}") };
                match v {
                    V::Str(_) | V::Null if ELEMENT_PARAMS.contains(&k.as_str()) => found(&role, v)?,
                    _ => each_element(v, &role, found)?,
                }
            }
        }
        V::Arr(items) => {
            for (i, v) in items.iter_mut().enumerate() {
                each_element(v, &format!("{role}[{i}]"), found)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn is_reference(role: &str) -> bool {
    let mut parts = role.split('.');
    parts.any(|p| matches!(p, "nominal" | "reference"))
}

/// The first parameter that counts the points of one element.
fn index_param(v: &V) -> Option<&str> {
    match v {
        V::Obj(o) => {
            o.iter().find_map(
                |(k, v)| {
                    if INDEX_PARAMS.contains(&k.as_str()) {
                        Some(k.as_str())
                    } else {
                        index_param(v)
                    }
                },
            )
        }
        V::Arr(items) => items.iter().find_map(index_param),
        _ => None,
    }
}

/// Whether coordinates of the data stand in the parameters: a measured side, or the points of a 3-2-1.
fn measured_literal(v: &V) -> bool {
    let coordinates = |v: &V| matches!(v, V::Arr(a) if matches!(a.first(), Some(V::Num(_) | V::Arr(_))));
    match v {
        V::Obj(o) => o
            .iter()
            .any(|(k, v)| (matches!(k.as_str(), "measured" | "points") && coordinates(v)) || measured_literal(v)),
        V::Arr(items) => items.iter().any(measured_literal),
        _ => false,
    }
}

/// Whether this build has `algorithm` behind `command`.
pub(crate) fn available(command: &str, algorithm: &str) -> bool {
    match command {
        ITERATIVE => algorithm == rps_run::ITER_ALGORITHM,
        VECTOR => algorithm == fid_align_solve::rps_vector::VECTOR_ALGORITHM_ID,
        _ => {
            let id = command.trim_end_matches("@1");
            runs::is_run(command)
                && runs::command_def(id).is_ok_and(|d| d.algorithms.iter().any(|a| a.to_string() == algorithm))
        }
    }
}

impl Workspace {
    /// The saved definitions, by name.
    pub fn definitions(&self) -> &BTreeMap<String, AlignmentDefinition> {
        &self.definitions
    }

    /// The name and the digest of the definition an alignment was recalled from: `{name, digest}`.
    pub fn recalled_from(&self, key: Uuid) -> Option<&V> {
        self.recalled.get(&key)
    }

    /// `align.save_alignment@1` with `{alignment, name, replace?}`. `describe` says how an element is
    /// found again. An error stores nothing.
    pub fn save_alignment(
        &mut self,
        params: &V,
        actor: &Actor<'_>,
        describe: &dyn Fn(&Uuid) -> Option<Selector>,
    ) -> R<V> {
        self.save(params, Some(actor), false, &mut |_, key| describe(key))
    }

    fn save(
        &mut self,
        params: &V,
        actor: Option<&Actor<'_>>,
        replayed: bool,
        describe: &mut dyn FnMut(&str, &Uuid) -> Option<Selector>,
    ) -> R<V> {
        let V::Obj(p) = params else { return Err(invalid()) };
        let (source, name) = (id(field(p, "alignment")?)?, string(field(p, "name")?)?);
        let replace = match p.get("replace") {
            None | Some(V::Bool(false)) => false,
            Some(V::Bool(true)) => true,
            _ => return Err(invalid()),
        };
        if !valid_name(name) {
            return Err(EditError::said(
                "invalid_name",
                "the name of a saved method has 1 to 128 of the characters A-Z, a-z, 0-9, _, . and -, and is not root",
            ));
        }
        if self.definitions.contains_key(name) && !replace {
            let why = format!(
                "{name}: a saved method has this name. Choose another one, or replace it with `--replace true`"
            );
            return Err(EditError::said("name_exists", &why));
        }
        let a = self.model.get(&source).ok_or_else(missing)?;
        let (command, used, _) = self.runs.get(&source).ok_or_else(missing)?;
        let mut used = used.clone();
        used.remove("parent");
        used.remove("dry_run");
        let mut used = V::Obj(used);
        // What was accepted once stays: a rule that came later must not close an old project.
        if let Some(k) = index_param(&used).filter(|_| !replayed) {
            let why = "counts the points of one element, which another part does not share; use features or point sets";
            return Err(EditError::said("index_selection", &format!("{k} {why}")));
        }
        if !replayed && measured_literal(&used) {
            let why = "measured coordinates belong to one part; make points or features of them and align to those";
            return Err(EditError::with("measured_literal", text(why)));
        }
        let mut inputs = Vec::new();
        each_element(&mut used, "", &mut |role, v| {
            if *v == V::Null {
                return Ok(());
            }
            let selector = describe(role, &id(v)?).ok_or_else(|| EditError::with("not_found", text(role)))?;
            inputs.push((role.to_string(), selector));
            *v = V::Null;
            Ok(())
        })?;
        let parent = a.parent().map(|above| self.definition_of(above.id)).transpose()?;
        let mut made = AlignmentDefinition {
            name: name.into(),
            command: command.clone(),
            algorithm: a.algorithm().to_string(),
            params: used,
            inputs,
            parent,
            source,
            source_digest: a.digest(),
            digest: a.digest(),
        };
        made.digest = value_digest(&made.content())?;
        let result = obj([
            ("name", text(name)),
            ("digest", text(made.digest.as_str())),
            ("inputs", V::Num(made.inputs.len() as f64)),
        ]);
        let mut event = Fields::from([
            ("command".to_string(), text(SAVE_ALIGNMENT)),
            ("entity".into(), V::Null),
            ("params".into(), params.clone()),
            ("result".into(), result.clone()),
            ("definition".into(), made.to_value()),
        ]);
        event.extend(actor.map(|a| ("actor".to_string(), V::Obj(a.members().into_iter().collect()))));
        self.journal.push(to_canonical_bytes(&V::Obj(event)).map_err(graph)?);
        self.definitions.insert(name.into(), made);
        Ok(result)
    }

    /// The name of the definition that stands for `key`: the one it was recalled from, else the first that
    /// was saved from it as it is.
    fn definition_of(&self, key: Uuid) -> R<String> {
        if let Some(V::Obj(link)) = self.recalled.get(&key) {
            return string(field(link, "name")?).map(str::to_string);
        }
        let digest = self.model.get(&key).ok_or_else(missing)?.digest();
        let mut saved = self.definitions.values();
        saved
            .find(|d| d.source == key && d.source_digest == digest)
            .map(|d| d.name.clone())
            .ok_or_else(|| EditError::with("parent_not_saved", text(&format!("save the parent alignment {key} first"))))
    }

    /// The alignments that stand for the definition `name`.
    fn standing_for(&self, name: &str) -> Vec<Uuid> {
        let keys = self.model.iter().map(crate::Alignment::id);
        keys.filter(|k| self.definition_of(*k).is_ok_and(|n| n == name)).collect()
    }

    /// Finds the elements for `align.recall_alignment@1` with `{name, bindings?: [{role, element}],
    /// parent?}`. `resolve` gives every element that a selector fits. Changes nothing.
    pub fn plan_recall(&self, params: &V, resolve: &dyn Fn(&Selector) -> Vec<Uuid>) -> R<Recall> {
        let V::Obj(p) = params else { return Err(invalid()) };
        let name = string(field(p, "name")?)?;
        let d = self.definitions.get(name).ok_or_else(|| {
            let known = self.definitions.keys().take(20).cloned().collect::<Vec<_>>().join(", ");
            let known = if known.is_empty() { "none".to_string() } else { known };
            EditError::said("not_found", &format!("no method is saved as {name}. The saved ones are: {known}"))
        })?;
        if !available(&d.command, &d.algorithm) {
            let why = format!("{} of an earlier version; run the method again and save that as {name}", d.algorithm);
            return Err(EditError::with("method_unavailable", text(&why)));
        }
        let mut bound = BTreeMap::new();
        for row in p.get("bindings").map(arr).transpose()?.unwrap_or_default() {
            let V::Obj(row) = row else { return Err(invalid()) };
            let role = string(field(row, "role")?)?;
            if !d.inputs.iter().any(|(r, _)| r == role) || bound.insert(role, id(field(row, "element")?)?).is_some() {
                let roles = d.inputs.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>().join(", ");
                return Err(EditError::with("invalid_params", text(&format!("role {role} is not one of {roles}"))));
            }
        }
        let mut failed = Vec::new();
        let mut one = |role: &str, label: String, found: Vec<Uuid>| {
            if let [key] = found[..] {
                return Some(key);
            }
            let why = match found.len() {
                0 if role != PARENT && !is_reference(role) && id(&text(&label)).is_ok() => {
                    "belongs to one part: name the one of this part"
                }
                0 => "is not in the project",
                _ => "is there more than once",
            };
            failed.push(if role == PARENT {
                format!(
                    "the alignment below it, saved as \"{label}\", {why}: recall that method first, or give `--parent`"
                )
            } else {
                format!("`{role}`, saved as {label}, {why}")
            });
            None
        };
        let mut elements = BTreeMap::new();
        for (role, selector) in &d.inputs {
            let found = match bound.get(role.as_str()) {
                Some(key) => vec![*key],
                // An element that is not in the project tree is always the same one. That is right for a
                // reference, but the data of the next part have to be named.
                None if matches!(selector, Selector::Id(_)) && !is_reference(role) => Vec::new(),
                None => resolve(selector),
            };
            elements.insert(role.as_str(), one(role, selector.label(), found));
        }
        let parent = match (optional(p.get(PARENT))?, &d.parent) {
            (Some(key), _) => Some(key),
            (None, Some(name)) => one(PARENT, name.clone(), self.standing_for(name)),
            (None, None) => None,
        };
        if !failed.is_empty() {
            let example = d
                .inputs
                .iter()
                .map(|(r, _)| r.as_str())
                .find(|r| failed.iter().any(|f| f.starts_with(&format!("`{r}`"))));
            let next = example.map_or_else(String::new, |role| {
                format!(
                    ". Import what is missing, and name each element that is to take the place, for example \
                     `--bindings '{{\"role\":\"{role}\",\"element\":\"ID or name\"}}'`. `fid project list-elements` shows them"
                )
            });
            let why = format!("the saved method \"{name}\" does not find what it needs: {}{next}", failed.join("; "));
            return Err(EditError::said("selector_unresolved", &why));
        }
        let mut used = d.params.clone();
        each_element(&mut used, "", &mut |role, v| {
            if let Some(Some(key)) = elements.get(role) {
                *v = id_value(key);
            }
            Ok(())
        })?;
        if let (V::Obj(o), Some(key)) = (&mut used, parent) {
            o.insert(PARENT.into(), id_value(&key));
        }
        Ok(Recall {
            command: d.command.clone(),
            params: used,
            asked: params.clone(),
            algorithm: d.algorithm.clone(),
            link: d.link(),
        })
    }

    /// Runs what [`Workspace::plan_recall`] planned as the alignment `key`; without one nothing is stored.
    pub fn recall(&mut self, plan: &Recall, key: Option<Uuid>, sources: &Sources, actor: Actor<'_>) -> R<V> {
        let mut stage = self.clone();
        let command = plan.command.as_str();
        let params = &plan.params;
        let V::Obj(asked) = &plan.asked else { return Err(invalid()) };
        let name = asked.get("new_name").map(string).transpose()?;
        let name = &stage.new_name(name, command, Some(string(field(asked, "name")?)?))?;
        let run = if runs::is_run(command) {
            let mut named = runs::Recorded::new(name);
            named.own_points = runs::takes_own_points(&plan.algorithm);
            stage.run_named(command, key, params, sources, actor, named)?
        } else {
            stage.run_rps_named(command, key, params, sources, actor, name)?
        };
        let Some(key) = key else { return Ok(obj([("recalled_from", plan.link.clone()), ("run", run)])) };
        let a = stage.model.get(&key).ok_or_else(missing)?;
        if a.algorithm().to_string() != plan.algorithm {
            return Err(EditError::with("method_unavailable", text(&plan.algorithm)));
        }
        let result = obj([
            ("alignment", id_value(&key)),
            ("recalled_from", plan.link.clone()),
            ("status", text(a.status().as_str())),
        ]);
        let event = obj([
            ("command", text(RECALL_ALIGNMENT)),
            ("entity", id_value(&key)),
            ("params", plan.asked.clone()),
            ("result", result.clone()),
        ]);
        stage.journal.push(to_canonical_bytes(&event).map_err(graph)?);
        stage.recalled.insert(key, plan.link.clone());
        *self = stage;
        let V::Obj(mut result) = result else { return Err(invalid()) };
        result.insert("run".into(), run);
        result.insert("name".into(), self.name_value(key));
        Ok(V::Obj(result))
    }

    /// Takes a journaled save or recall. A save is made again from the alignment it names, and a recall has
    /// to stand on a run and a definition that are there; an event that differs is refused.
    pub(crate) fn replay_library(&mut self, event: &[u8], o: &Fields) -> R<V> {
        let params = field(o, "params")?;
        if string(field(o, "command")?)? == SAVE_ALIGNMENT {
            let made = AlignmentDefinition::from_value(field(o, "definition")?)?;
            let mut stage = self.clone();
            let mut inputs = made.inputs.iter();
            // An earlier build did not say who saved it. Then nobody stands behind it.
            let actor = crate::adopt::actor_of(o)?;
            let result = stage.save(params, actor.as_ref(), true, &mut |role, _| {
                inputs.next().filter(|(r, _)| r == role).map(|(_, selector)| selector.clone())
            })?;
            if stage.journal.last().map(Vec::as_slice) != Some(event) {
                return Err(EditError::new("replay_mismatch"));
            }
            *self = stage;
            return Ok(result);
        }
        let V::Obj(p) = params else { return Err(invalid()) };
        let (key, result) = (id(field(o, "entity")?)?, field(o, "result")?);
        let d = self.definitions.get(string(field(p, "name")?)?).ok_or_else(missing)?;
        let a = self.model.get(&key).ok_or_else(missing)?;
        let expected =
            obj([("alignment", id_value(&key)), ("recalled_from", d.link()), ("status", text(a.status().as_str()))]);
        let ran = self.runs.get(&key).is_some_and(|r| r.0 == d.command);
        if !ran || *result != expected || parse_id(&key.to_string()).is_none() {
            return Err(EditError::new("replay_mismatch"));
        }
        let link = d.link();
        let mut stage = self.clone();
        stage.recalled.insert(key, link);
        // The run is the event before this one. In an earlier version it has no name, and it is called after the method.
        if let Some(V::Obj(run)) = self.journal.last().and_then(|e| fid_canon::parse(e).ok()) {
            if !run.contains_key("name") {
                stage.names.remove(&key);
                stage.takes_name(key, &run, &d.command)?;
            }
        }
        stage.journal.push(event.to_vec());
        *self = stage;
        Ok(expected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REQ-005: a version that this build does not have is not replaced by the one it has.
    #[test]
    fn only_the_exact_version_is_available() {
        for (command, algorithm) in [
            (crate::RUN_321, fid_align_solve::RPS321_ALGORITHM_ID),
            (runs::PREALIGN_CMD, runs::PREALIGN_ALGORITHM_ID),
            (ITERATIVE, rps_run::ITER_ALGORITHM),
        ] {
            assert!(available(command, algorithm), "{command}");
            assert!(!available(command, &format!("{algorithm}1")), "{command}");
        }
        assert!(!available("align.run_other@1", fid_align_solve::RPS321_ALGORITHM_ID));
        let definition = AlignmentDefinition {
            name: "old".into(),
            command: crate::RUN_321.into(),
            algorithm: fid_align_solve::RPS321_ALGORITHM_ID.replace("@1.2.0", "@0.9.0"),
            params: V::Null,
            inputs: vec![],
            parent: None,
            source: Uuid::from_u128(1),
            source_digest: Digest::from_bytes([0; 32]),
            digest: Digest::from_bytes([0; 32]),
        };
        let mut w = Workspace::default();
        w.definitions.insert("old".into(), definition);
        let e = w.plan_recall(&obj([("name", text("old"))]), &|_| vec![]).map(|_| ()).map_err(|e| e.code);
        assert_eq!(e, Err("method_unavailable".to_string()));
    }
}
