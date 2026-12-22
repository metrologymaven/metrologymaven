//! Which entities a view shows (spec nodes `VIZ.VIEW.VISIB.*`).

/// Rules, filters and layers, and their evaluation (`VIZ.VIEW.VISIB.MODEL`). The types live with
/// the [`ViewState`](crate::state::ViewState) that stores them.
pub mod model {
    pub use fid_view_state::state::{visib::*, VisibilityRule};
}

/// The operations of `view.set_visibility@1` (`VIZ.VIEW.VISIB.CMD`).
pub mod cmd {
    use super::model::{
        visible_entities, EntityFacts, EntityQuery, ExplorerFilter, FilterAction, Layer, Members, QueryError,
        VisibilityRule,
    };
    use crate::state::{EntityId, ViewState, ViewStateError};
    use fid_canon::CValue as V;
    use std::collections::{BTreeMap, BTreeSet};
    use std::fmt;

    /// Why a call changes nothing.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Error {
        UnknownEntity(String),
        UnknownFilter(u32),
        UnknownLayer(u32),
        Query(QueryError),
        /// An argument that is missing, or that the operation does not take.
        InvalidParams(String),
        /// The new state is over a limit of the model.
        State(ViewStateError),
    }
    impl fmt::Display for Error {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::UnknownEntity(id) => write!(f, "UnknownEntity: {id}"),
                Self::UnknownFilter(id) => write!(f, "UnknownFilter: {id}"),
                Self::UnknownLayer(id) => write!(f, "UnknownLayer: {id}"),
                Self::Query(e) => write!(f, "{e}"),
                Self::InvalidParams(why) => write!(f, "InvalidParams: {why}"),
                Self::State(e) => write!(f, "{e}"),
            }
        }
    }
    impl std::error::Error for Error {}
    impl From<QueryError> for Error {
        fn from(e: QueryError) -> Self {
            Self::Query(e)
        }
    }

    /// What a call did.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Outcome {
        pub visible_count: usize,
        /// The filter or layer that was added or changed.
        pub id: Option<u32>,
    }

    struct Args<'a> {
        op: &'a str,
        map: &'a BTreeMap<String, V>,
    }
    impl<'a> Args<'a> {
        /// The operation and its arguments. `takes` names those it reads.
        fn check(&self, takes: &[&str]) -> Result<(), Error> {
            let extra =
                self.map.keys().find(|k| !["viewport", "op"].contains(&k.as_str()) && !takes.contains(&k.as_str()));
            extra.map_or(Ok(()), |k| Err(Error::InvalidParams(format!("{} takes no {k}", self.op))))
        }
        fn missing(&self, name: &str) -> Error {
            Error::InvalidParams(format!("{} needs {name}", self.op))
        }
        fn text(&self, name: &str) -> Result<Option<&'a str>, Error> {
            match self.map.get(name) {
                None => Ok(None),
                Some(V::Str(t)) => Ok(Some(t)),
                Some(_) => Err(Error::InvalidParams(format!("{name} is text"))),
            }
        }
        fn id(&self) -> Result<Option<u32>, Error> {
            match self.map.get("id") {
                None => Ok(None),
                Some(V::Num(n)) if n.fract() == 0. && (0. ..=f64::from(u32::MAX)).contains(n) => Ok(Some(*n as u32)),
                Some(_) => Err(Error::InvalidParams("id is a whole number".into())),
            }
        }
        fn query(&self) -> Result<Option<EntityQuery>, Error> {
            Ok(self.text("query")?.map(EntityQuery::parse).transpose()?)
        }
        /// The entities named, all of which the document must hold.
        fn entities(&self, document: &[EntityFacts<'_>]) -> Result<Option<BTreeSet<EntityId>>, Error> {
            let Some(value) = self.map.get("entities") else { return Ok(None) };
            let V::Arr(list) = value else { return Err(Error::InvalidParams("entities is a list".into())) };
            let known: BTreeSet<EntityId> = document.iter().map(|e| e.id).collect();
            let mut out = BTreeSet::new();
            for item in list {
                let V::Str(text) = item else { return Err(Error::InvalidParams("entities is a list of IDs".into())) };
                let id = EntityId::parse(text).ok().filter(|id| known.contains(id));
                out.insert(id.ok_or_else(|| Error::UnknownEntity(text.clone()))?);
            }
            if out.is_empty() {
                return Err(self.missing("at least one entity"));
            }
            Ok(Some(out))
        }
    }

    fn next_id(used: impl Iterator<Item = u32>) -> Result<u32, Error> {
        let next = used.max().map_or(Some(1), |id| id.checked_add(1));
        next.ok_or_else(|| Error::InvalidParams("no ID is left".into()))
    }

    /// Applies one call to a view. On an error the view is as it was.
    ///
    /// `isolate` and `show-only` replace the rules and the filters by one filter that decides about
    /// every entity. `show-all` removes the rules and the filters and shows every layer.
    pub fn set_visibility(view: &mut ViewState, document: &[EntityFacts<'_>], params: &V) -> Result<Outcome, Error> {
        let V::Obj(map) = params else { return Err(Error::InvalidParams("an object is expected".into())) };
        let Some(V::Str(op)) = map.get("op") else { return Err(Error::InvalidParams("op is missing".into())) };
        let args = Args { op, map };
        let mut next = view.clone();
        let mut id = None;
        let mut alone = |next: &mut ViewState, query| {
            next.visibility.clear();
            next.filters = vec![ExplorerFilter { id: 1, query, action: FilterAction::Only }];
            id = Some(1);
        };
        match op.as_str() {
            "show" | "hide" => {
                args.check(&["entities"])?;
                let entities = args.entities(document)?.ok_or_else(|| args.missing("entities"))?;
                next.visibility.retain(|r| !entities.contains(&r.entity));
                let visible = op == "show";
                next.visibility.extend(entities.into_iter().map(|entity| VisibilityRule { entity, visible }));
            }
            "isolate" => {
                args.check(&["entities"])?;
                let entities = args.entities(document)?.ok_or_else(|| args.missing("entities"))?;
                alone(&mut next, EntityQuery::of_ids(entities));
            }
            "show-only" => {
                args.check(&["query"])?;
                alone(&mut next, args.query()?.ok_or_else(|| args.missing("a query"))?);
            }
            "show-all" => {
                args.check(&[])?;
                next.visibility.clear();
                next.filters.clear();
                next.layers.iter_mut().for_each(|l| l.visible = true);
            }
            "add-filter" => {
                args.check(&["query", "action"])?;
                let query = args.query()?.ok_or_else(|| args.missing("a query"))?;
                let action = args.text("action")?.and_then(FilterAction::parse);
                let action = action.ok_or_else(|| args.missing("an action: show, hide or only"))?;
                let new = next_id(next.filters.iter().map(|f| f.id))?;
                next.filters.push(ExplorerFilter { id: new, query, action });
                id = Some(new);
            }
            "remove-filter" => {
                args.check(&["id"])?;
                let old = args.id()?.ok_or_else(|| args.missing("an id"))?;
                let before = next.filters.len();
                next.filters.retain(|f| f.id != old);
                if next.filters.len() == before {
                    return Err(Error::UnknownFilter(old));
                }
            }
            "set-layer" => {
                args.check(&["id", "name", "entities", "query", "visible"])?;
                let members = match (args.entities(document)?, args.query()?) {
                    (Some(_), Some(_)) => {
                        return Err(Error::InvalidParams("give entities or a query, not both".into()))
                    }
                    (Some(ids), None) => Some(Members::Entities(ids)),
                    (None, query) => query.map(Members::Query),
                };
                let visible = match map.get("visible") {
                    None => None,
                    Some(V::Bool(on)) => Some(*on),
                    Some(_) => return Err(Error::InvalidParams("visible is true or false".into())),
                };
                let name = args.text("name")?.map(str::to_string);
                id = Some(match args.id()? {
                    Some(old) => {
                        let layer = next.layers.iter_mut().find(|l| l.id == old).ok_or(Error::UnknownLayer(old))?;
                        layer.name = name.unwrap_or_else(|| layer.name.clone());
                        layer.members = members.unwrap_or_else(|| layer.members.clone());
                        layer.visible = visible.unwrap_or(layer.visible);
                        old
                    }
                    None => {
                        let new = next_id(next.layers.iter().map(|l| l.id))?;
                        next.layers.push(Layer {
                            id: new,
                            name: name.ok_or_else(|| args.missing("a name for the new layer"))?,
                            members: members.ok_or_else(|| args.missing("entities or a query"))?,
                            visible: visible.unwrap_or(true),
                        });
                        new
                    }
                });
            }
            "toggle-layer" => {
                args.check(&["id"])?;
                let old = args.id()?.ok_or_else(|| args.missing("an id"))?;
                let layer = next.layers.iter_mut().find(|l| l.id == old).ok_or(Error::UnknownLayer(old))?;
                layer.visible = !layer.visible;
                id = Some(old);
            }
            other => return Err(Error::InvalidParams(format!("{other} is not an operation"))),
        }
        next.validate().map_err(Error::State)?;
        next.sort_collections();
        let visible_count = visible_entities(&next, document.iter().copied()).len();
        *view = next;
        Ok(Outcome { visible_count, id })
    }
}
