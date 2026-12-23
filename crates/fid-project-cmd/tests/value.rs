//! Spec node CORE.PRJ.TREE.VALUE on a state in memory: what no command can make yet (AC-6), the
//! definition and cancellation. The other criteria stand in `fid-compose`, on a real project.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use fid_bus::error::{BusError, Code};
use fid_bus::handler::{
    CancelSource, CancelToken, EntityId, EntityRef, HandlerCtx, HandlerError, HandlerSet, SettingKey, StateView,
    ValidParams,
};
use fid_bus::principal::{Channel, ChannelKind, Identity, PrincipalId, SessionId, SessionKey, SessionTable};
use fid_canon::{CValue, Digest};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, TreeEvent, Uuid, ELEMENT_CREATED, ELEMENT_SLOT_SET};
use fid_project_cmd::tree::TreeState;
use fid_project_cmd::value::{command_defs, register, show_value};
use fid_registry::{check_schema, validate, Catalogue, CommandDecl};

const NAMESPACE: Uuid = Uuid::from_u128(0x6ba7_b810_9dad_11d1_80b4_00c0_4fd4_30c8);
const ELEMENT: Uuid = Uuid::from_u128(0x0190_a0b0_0000_7000_8000_0000_0000_0001);

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn digest() -> String {
    format!("sha256:{}", "a".repeat(64))
}

fn value() -> CValue {
    obj([("kind", text("test")), ("size", CValue::Num(0.25))])
}

/// A tree, and one more entity under the digest.
struct Held {
    tree: TreeState,
    id: EntityId,
    kind: Option<&'static str>,
    body: CValue,
}

impl StateView for Held {
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        match self.kind {
            Some(kind) if *id == self.id => Some(EntityRef { id: &self.id, kind, body: &self.body }),
            _ => self.tree.entity(id),
        }
    }
    fn head(&self) -> Digest {
        self.tree.head()
    }
    fn setting(&self, key: &SettingKey) -> Option<CValue> {
        self.tree.setting(key)
    }
}

/// One element whose slot went through `states`, the first time with the digest.
fn state(states: &[&str], kind: Option<&'static str>) -> Held {
    let mut types = ElementTypeRegistry::new();
    types.register(ElementTypeDef::new("test.plane", obj([("type", text("object"))]), "plane").unwrap()).unwrap();
    let mut tree = Tree::new(NAMESPACE, Arc::new(types)).unwrap();
    let mut events = vec![TreeEvent::new(
        ELEMENT_CREATED,
        obj([
            ("id", text(&ELEMENT.to_string())),
            ("meta", obj([])),
            ("name", text("p")),
            ("parent", text(&tree.root().to_string())),
            ("type", text("test.plane")),
            ("visible", CValue::Bool(true)),
        ]),
    )];
    events.extend(states.iter().map(|state| {
        let body = obj([
            ("digest", text(&digest())),
            ("element", text(&ELEMENT.to_string())),
            ("stage", text(&tree.active_stage().to_string())),
            ("state", text(state)),
        ]);
        TreeEvent::new(ELEMENT_SLOT_SET, body)
    }));
    tree.apply_commit(&events).unwrap();
    let tree = TreeState::new(tree, Digest([0x42; 32])).unwrap();
    Held { tree, id: EntityId::new(&digest()).unwrap(), kind, body: value() }
}

fn call() -> CValue {
    obj([("id", text(&ELEMENT.to_string()))])
}

fn refused(held: &Held, call: &CValue) -> BusError {
    show_value(held, call, NAMESPACE).unwrap_err()
}

/// AC-6 and REQ-003: the state is that of the slot, and the type that of the element.
#[test]
fn the_result_says_what_the_slot_says() {
    for (states, last) in
        [(&["current"][..], "current"), (&["current", "outdated"], "outdated"), (&["failed"], "failed")]
    {
        let held = state(states, Some("value.test"));
        let stage = held.tree.tree().active_stage().to_string();
        let want = obj([
            ("digest", text(&digest())),
            ("id", text(&ELEMENT.to_string())),
            ("stage", text(&stage)),
            ("state", text(last)),
            ("type", text("test.plane")),
            ("value", value()),
        ]);
        assert_eq!(show_value(&held, &call(), NAMESPACE).unwrap(), want);
        // The default stage by its ID.
        let named = obj([("id", text(&ELEMENT.to_string())), ("stage", text(&stage))]);
        assert_eq!(show_value(&held, &named, NAMESPACE).unwrap(), want);
    }
}

/// AC-6: nothing is shown that is not a value under the digest of the slot.
#[test]
fn a_value_that_is_not_held_is_refused() {
    for kind in [None, Some("element"), Some("values")] {
        let e = refused(&state(&["current"], kind), &call());
        assert_eq!((e.code(), e.reason()), (Code::Precondition, "false"), "{kind:?}");
        assert!(e.detail().as_untrusted_str().contains(&digest()), "{e:?}");
    }
    let e = refused(&state(&[], Some("value.test")), &call());
    assert_eq!((e.code(), e.reason()), (Code::Precondition, "false"));
    assert!(e.detail().as_untrusted_str().contains("no value in stage"), "{e:?}");
}

#[test]
fn the_definition_is_that_of_a_reading_command() {
    let defs = command_defs().unwrap();
    let catalogue = Catalogue::geo_frame().unwrap();
    let [def] = &defs[..] else { panic!("{}", defs.len()) };
    let CValue::Obj(o) = def.to_value() else { panic!() };
    for (field, want) in
        [("side_effect", "R0"), ("mcp_projection", "exposed"), ("determinism", "D0"), ("undo", "not_undoable")]
    {
        assert_eq!(o[field], text(want), "{field}");
    }
    assert_eq!(o["exposure"], CValue::Arr(vec![text("cli"), text("mcp")]));
    assert_eq!(check_schema(&def.params_schema, &catalogue), vec![]);
    // The kind `area` comes with the constructions; the catalogue of the whole program has it. Only the
    // squares of a tangential fit are one.
    let area: Vec<_> = check_schema(&def.result_schema, &catalogue).into_iter().map(|e| e.pointer).collect();
    assert_eq!(area, ["/properties/value/anyOf/1/properties/tangent/anyOf/1/properties/objective/x-quantity"]);
    assert_eq!(validate(&[CommandDecl::from_def(def)]).len(), 1);
}

struct Desk {
    session: SessionKey,
}

impl Channel for Desk {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Gui
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(Identity::new(PrincipalId::new("desk").unwrap()))
    }
    fn session(&self) -> &SessionKey {
        &self.session
    }
}

#[test]
fn a_cancelled_call_gives_nothing() {
    let mut table = SessionTable::new();
    let desk = Desk { session: table.open_session(SessionId::new("desk-1").unwrap()).unwrap() };
    let mut set = HandlerSet::new();
    register(&mut set, NAMESPACE, None).unwrap();
    let handler = set.get("project.show_value@1").unwrap();
    let (held, params) = (state(&["current"], Some("value.test")), ValidParams::for_tests(call()));
    let run = |token| handler.run_with_result(&held, &params, &HandlerCtx::derive(&table, &desk, 0, token).unwrap());
    let (events, result) = run(CancelToken::never()).unwrap();
    assert!(events.is_empty() && result.is_some());
    let source = CancelSource::new();
    source.cancel();
    assert!(matches!(run(source.token()), Err(HandlerError::Cancelled)));
}
