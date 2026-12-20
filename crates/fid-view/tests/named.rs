#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view::{
    named::*,
    state::{self, LegendLayoutRef, References},
};
use std::collections::BTreeMap;

struct Doc(Option<Uuid>);
impl References for Doc {
    fn has_entity(&self, id: &Uuid) -> bool {
        self.0 != Some(*id)
            && include_str!("../../../fixtures/viz/scene-doc-small/doc.txt")
                .lines()
                .any(|line| line.starts_with(&id.to_string()))
    }
    fn has_colormap(&self, _: &Digest) -> bool {
        true
    }
    fn has_legend_layout(&self, _: &LegendLayoutRef) -> bool {
        true
    }
    fn has_label_set(&self, _: &Uuid) -> bool {
        true
    }
}

fn next() -> impl FnMut() -> Result<Uuid, Error> {
    let mut counter = 0x01900000000070008000000000000000u128;
    move || {
        counter += 1;
        Ok(Uuid::from_u128(counter))
    }
}
fn field<'a>(v: &'a V, k: &str) -> &'a str {
    if let V::Obj(o) = v {
        if let Some(V::Str(s)) = o.get(k) {
            return s;
        }
    }
    panic!("no {k}")
}
fn initial() -> Store {
    let mut s = Store::default();
    s.viewports.insert(
        "main".into(),
        state::parse_canonical(include_bytes!("../../../fixtures/viz/golden-cube/clipped.json")).unwrap(),
    );
    s
}

#[test]
fn registry_cli_mcp_undo_and_exact_replay() {
    let rules: Vec<_> = declarations().iter().map(|d| d.to_validation()).collect();
    assert_eq!(fid_registry::validate(&rules), vec![]);
    let defs = command_defs().unwrap();
    assert_eq!(defs.len(), 5);
    let mut store = initial();
    let mut alloc = next();
    let mut ctx = Context { store: &mut store, refs: &Doc(None), allocate: &mut alloc };
    let expected = ctx.store.viewports["main"].digest().unwrap();
    let saved =
        invoke_cli(&mut ctx, &["fid", "view", "save-view", "--viewport", "main", "--name", "Top clip", "--json"])
            .unwrap();
    assert_eq!(field(&saved, "digest"), expected.as_str());
    assert_eq!(ctx.store.journal()[0].command(), "view.save_view@1");
    let id = field(&saved, "view_id");
    let key = Uuid::parse(id).unwrap();
    let original = ctx.store.views()[&key].clone();
    invoke_mcp(
        &mut ctx,
        "view_rename_view",
        &V::Obj(BTreeMap::from([("view_id".into(), V::Str(id.into())), ("name".into(), V::Str("New name".into()))])),
    )
    .unwrap();
    let rows = list_views(&mut ctx, ListParams {}).unwrap().views;
    assert_eq!(rows[0].name, "New name");
    assert_eq!(rows[0].digest, expected.as_str());
    assert_eq!(rows[0].created_entry, original.created.map(|d| d.to_string()));
    assert_eq!(ctx.store.journal().len(), 2);
    invoke_cli(&mut ctx, &["delete-view", "--view", id]).unwrap();
    assert!(ctx.store.views().is_empty());
    assert_eq!(initial().replay(ctx.store.journal(), ctx.refs), ReplayOutcome::Identical);
    ctx.store.undo_delete().unwrap();
    assert_eq!(ctx.store.views()[&key].payload, original.payload);
    assert_eq!(initial().replay(ctx.store.journal(), ctx.refs), ReplayOutcome::Identical);
    for (cmd, err) in [
        (vec!["save-view", "--viewport", "main", "--name", "oops\u{7}"], Error::InvalidName),
        (vec!["save-view", "--viewport", "other", "--name", "ok"], Error::UnknownViewport),
        (vec!["rename-view", "--view", "bogus", "--name", "abc"], Error::UnknownView),
        (vec!["restore-view", "--view", "bogus"], Error::UnknownView),
    ] {
        assert_eq!(invoke_cli(&mut ctx, &cmd), Err(err));
    }
    assert_eq!(ctx.store.journal().len(), 2);
}

#[test]
fn package_restore_and_partial_rejection() {
    let bytes = include_bytes!("../../../fixtures/viz/named-views/namedviews.json");
    let imported = export::read(bytes).unwrap();
    assert_eq!(imported.views.len(), 5);
    assert_eq!(export::write(&imported.views).unwrap(), bytes);
    let mut store = initial();
    let mut alloc = next();
    let mut ctx = Context { store: &mut store, refs: &Doc(None), allocate: &mut alloc };
    for v in imported.views.values() {
        let s = state::parse_canonical(&v.payload).unwrap();
        ctx.store.viewports.insert("main".into(), s);
        let saved = save_view(&mut ctx, Save { viewport: "main".into(), name: v.name.clone() }).unwrap();
        assert_eq!(saved.view_id, v.id.to_string());
        assert_eq!(saved.digest, v.digest.as_str());
    }
    assert_eq!(export::write(ctx.store.views()).unwrap(), bytes);
    let before = ctx.store.clone();
    for v in imported.views.values() {
        let result = invoke_cli(&mut ctx, &["restore-view", "--view", &v.id.to_string(), "--json"]).unwrap();
        assert_eq!(field(&result, "view_state_digest"), v.digest.as_str());
        assert_eq!(ctx.store.viewports["main"].to_canonical_bytes().unwrap(), v.payload);
    }
    assert_eq!(before.replay(&ctx.store.journal()[5..], ctx.refs), ReplayOutcome::Identical);
    let id = Uuid::parse("00000000-0000-4000-8000-00000000000b").unwrap();
    let deleted = Doc(Some(id));
    ctx.refs = &deleted;
    let view = imported.views.values().next().unwrap();
    let r = restore_view(&mut ctx, Restore { viewport: None, view_id: view.id.to_string() }).unwrap();
    assert_eq!(r.missing.len(), 1);
    assert_eq!(r.missing[0].id, id.to_string());
    assert!(ctx.store.viewports["main"].visibility.is_empty());
    assert_ne!(r.view_state_digest, view.digest.as_str());
    let tampered = std::str::from_utf8(bytes).unwrap().replacen("\"visible\":true", "\"visible\":false", 1);
    let partial = export::read(tampered.as_bytes()).unwrap();
    assert_eq!(partial.views.len(), 4);
    assert_eq!(partial.rejected.get(&view.id), Some(&Error::DigestMismatch));
}

#[test]
fn layout_roundtrip() {
    let mut store = initial();
    store.layout = Some(V::Obj(BTreeMap::from([("layout".into(), V::Str("split".into()))])));
    store.viewports.insert("other".into(), store.viewports["main"].clone());
    let mut alloc = next();
    let mut ctx = Context { store: &mut store, refs: &Doc(None), allocate: &mut alloc };
    let saved = save_view(&mut ctx, Save { viewport: "main".into(), name: "pair".into() }).unwrap();
    ctx.store.layout = None;
    ctx.store.viewports.clear();
    let restored = restore_view(&mut ctx, Restore { viewport: None, view_id: saved.view_id }).unwrap();
    assert_eq!(restored.view_state_digest, saved.digest);
    assert_eq!(ctx.store.viewports.len(), 2);
    assert!(ctx.store.layout.is_some());
}

#[test]
fn restore_one_view_after_splitting_records_only_the_resolved_viewport() {
    let mut store = initial();
    let mut allocate = next();
    let mut ctx = Context { store: &mut store, refs: &Doc(None), allocate: &mut allocate };
    let saved = save_view(&mut ctx, Save { viewport: "main".into(), name: "solo".into() }).unwrap();
    let (kind, body) = ctx.store.operation().unwrap();
    let mut reopened = initial();
    let entry = Digest::from_bytes([1; 32]);
    reopened.fold_operation(kind, &body, entry).unwrap();
    for s in [&mut *ctx.store, &mut reopened] {
        s.layout = Some(V::Obj(BTreeMap::from([("layout".into(), V::Str("split".into()))])));
        s.viewports.get_mut("main").unwrap().visibility.clear();
        s.viewports.insert("other".into(), s.viewports["main"].clone());
    }
    let other = reopened.viewports["other"].digest().unwrap();
    let result = restore_view(&mut ctx, Restore { viewport: None, view_id: saved.view_id }).unwrap();
    let (kind, body) = ctx.store.operation().unwrap();
    assert_eq!(field(&body, "digest"), result.view_state_digest);
    reopened.fold_operation(kind, &body, Digest::from_bytes([2; 32])).unwrap();
    assert_eq!(reopened.layout, ctx.store.layout);
    assert_eq!(reopened.viewports["main"].digest().unwrap().as_str(), saved.digest);
    assert_eq!(reopened.viewports["other"].digest().unwrap(), other);
}
