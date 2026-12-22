//! Elements that come with a value in one event, as a point set does ([`crate::given`]) and a fitted
//! feature. Spec node `GEO.TYPES.GIVEN`.
//!
//! The body of such an event is `{digest, id, name, parent, stage, value}`. `value` is canonical
//! JSON and `digest` is its SHA-256. The element tree reads the event as a new element whose slot in
//! `stage` is `current` with that digest ([`tree_events`]). The state view holds the value as an
//! entity whose ID is the digest, where [`current_value`] finds it.

use std::collections::BTreeMap;

use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{EntityId, StateView};
use fid_canon::{to_canonical_bytes, CValue};
use fid_project::{
    tree_root_id, value_digest, ContainerView, ElementName, IdIndex, IdService, ObservationSource, TreeError,
    TreeEvent, Uuid, ELEMENT_CREATED, ELEMENT_SLOT_SET, GROUP_KIND,
};
use fid_types::Digest;

const EVENT_KEYS: [&str; 6] = ["digest", "id", "name", "parent", "stage", "value"];

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

struct ViewIndex<'a>(&'a dyn ContainerView);

impl IdIndex for ViewIndex<'_> {
    fn contains_id(&self, id: &Uuid) -> bool {
        self.0.entity(id).is_some()
    }
}

fn opt_uuid(o: &BTreeMap<String, CValue>, key: &str) -> Result<Option<Uuid>, TreeError> {
    let bad = || TreeError::Schema(format!("{key} is not a UUID"));
    match o.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) => Uuid::parse(s).map(Some).map_err(|_| bad()),
        Some(_) => Err(bad()),
    }
}

/// The digest of a value.
pub fn digest_of(value: &CValue) -> Result<Digest, TreeError> {
    let bytes = to_canonical_bytes(value).map_err(|e| TreeError::Schema(format!("the value is not canonical: {e}")))?;
    Ok(value_digest(&bytes))
}

/// What a new element is called and where it goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub id: Uuid,
    pub name: ElementName,
    pub parent: Uuid,
    pub stage: Uuid,
}

impl Place {
    /// From the parameters `name`, `parent` (the root group when it is left out) and `id` (a new
    /// UUIDv7 when it is left out) of a call.
    pub fn of_call(
        view: &dyn ContainerView,
        call: &BTreeMap<String, CValue>,
        stage: Uuid,
        namespace: Uuid,
        source: &mut dyn ObservationSource,
    ) -> Result<Place, TreeError> {
        let Some(CValue::Str(name)) = call.get("name") else {
            return Err(TreeError::Schema("name must be a text".to_string()));
        };
        let name = ElementName::new(name)?;
        let parent = match opt_uuid(call, "parent")? {
            Some(p) => p,
            None => tree_root_id(namespace)?,
        };
        if !matches!(view.entity(&parent), Some((GROUP_KIND, _))) {
            return Err(TreeError::BadReference(format!("parent {parent} is not a group of this project")));
        }
        let imported = opt_uuid(call, "id")?;
        let index = ViewIndex(view);
        let mut ids = IdService::new(namespace, source, &index);
        let id = match imported {
            Some(id) => ids.import_uuid(id)?,
            None => ids.new_v7()?,
        };
        Ok(Place { id, name, parent, stage })
    }

    /// The event that makes the element with `value`.
    pub fn event(&self, event_type: &str, value: CValue) -> Result<TreeEvent, TreeError> {
        Ok(TreeEvent::new(
            event_type,
            obj([
                ("digest", text(digest_of(&value)?.as_str())),
                ("id", text(&self.id.to_string())),
                ("name", text(self.name.as_untrusted_str())),
                ("parent", text(&self.parent.to_string())),
                ("stage", text(&self.stage.to_string())),
                ("value", value),
            ]),
        ))
    }
}

fn body_of<'b>(event_type: &str, body: &'b CValue) -> Result<&'b BTreeMap<String, CValue>, TreeError> {
    match body {
        CValue::Obj(o) if o.keys().map(String::as_str).eq(EVENT_KEYS) => Ok(o),
        _ => Err(TreeError::Schema(format!("{event_type} body must have exactly the keys {EVENT_KEYS:?}"))),
    }
}

/// The digest and the value of an event. `schema` when the digest is not that of the value.
pub fn read<'b>(event_type: &str, body: &'b CValue) -> Result<(Digest, &'b CValue), TreeError> {
    let o = body_of(event_type, body)?;
    let value = o.get("value").unwrap_or(&CValue::Null);
    let digest = digest_of(value)?;
    if o.get("digest") != Some(&text(digest.as_str())) {
        return Err(TreeError::Schema("the digest is not that of the value".to_string()));
    }
    Ok((digest, value))
}

/// What the event means to the element tree: an element of type `element_type`, and its slot.
pub fn tree_events(event_type: &str, body: &CValue, element_type: &str) -> Result<Vec<TreeEvent>, TreeError> {
    let (digest, _) = read(event_type, body)?;
    let o = body_of(event_type, body)?;
    let get = |k: &str| o.get(k).cloned().unwrap_or(CValue::Null);
    Ok(vec![
        TreeEvent::new(
            ELEMENT_CREATED,
            obj([
                ("id", get("id")),
                ("meta", obj([])),
                ("name", get("name")),
                ("parent", get("parent")),
                ("type", text(element_type)),
                ("visible", CValue::Bool(true)),
            ]),
        ),
        TreeEvent::new(
            ELEMENT_SLOT_SET,
            obj([
                ("digest", text(digest.as_str())),
                ("element", get("id")),
                ("stage", get("stage")),
                ("state", text("current")),
            ]),
        ),
    ])
}

fn broken(m: String) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&m))
}

/// The value of `element` in `stage`, with its digest. `bad_reference` when there is no element of
/// this type, `precondition/false` when it has no current value there.
pub fn current_value<'v>(
    view: &'v dyn StateView,
    element: &Uuid,
    element_type: &str,
    stage: &Uuid,
) -> Result<(Digest, &'v CValue), BusError> {
    let digest = current_digest(view, element, element_type, stage)?;
    let value = view.entity(&EntityId::new(digest.as_str())?).map(|e| e.body);
    let value = value.ok_or_else(|| broken(format!("the project does not hold the value {digest}")))?;
    Ok((digest, value))
}

/// The digest that `element` has in `stage`. Refuses like [`current_value`], for elements whose
/// value is not in the state view, such as CAD bodies.
pub fn current_digest(
    view: &dyn StateView,
    element: &Uuid,
    element_type: &str,
    stage: &Uuid,
) -> Result<Digest, BusError> {
    let body = match view.entity(&EntityId::new(&element.to_string())?) {
        Some(e) if e.kind == element_type => e.body,
        _ => {
            let m = format!("{element} is not an element of type {element_type}");
            return Err(BusError::Validation(ValidationReason::BadReference, Detail::new(&m)));
        }
    };
    fn member<'v>(v: &'v CValue, k: &str) -> Option<&'v CValue> {
        if let CValue::Obj(o) = v {
            o.get(k)
        } else {
            None
        }
    }
    let slot = member(body, "slots").and_then(|s| member(s, &stage.to_string()));
    let slot = slot.ok_or_else(|| broken(format!("element {element} has no slot for stage {stage}")))?;
    let digest = match (member(slot, "state"), member(slot, "digest")) {
        (Some(CValue::Str(state)), Some(CValue::Str(digest))) if state == "current" => digest,
        _ => {
            let m = format!("element {element} has no current value in the active stage");
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&m)));
        }
    };
    Digest::parse(digest).map_err(|_| broken("a slot without a digest".to_string()))
}
