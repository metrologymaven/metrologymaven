//! Project command handlers and CLI/MCP projections.
use super::*;
fn parse_id(s: &str) -> Result<Uuid, Error> {
    Uuid::parse(s).map_err(|_| Error::UnknownView)
}

impl NamedCommands for Context<'_> {
    fn save_view(&mut self, p: Save) -> Result<Saved, Error> {
        validate_name(&p.name)?;
        if self.store.views.len() >= export::MAX_VIEWS {
            return Err(Error::LimitExceeded);
        }
        let payload = self.store.capture(&p.viewport)?.encode()?;
        let hash = digest(&payload);
        let id = (self.allocate)()?;
        if !valid_id(id)
            || self.store.views.contains_key(&id)
            || self.store.journal.iter().any(|e| matches!(e,Event::Save{element,..} if element.id==id))
        {
            return Err(Error::InvalidId);
        }
        let event = V::Arr(vec![
            V::Str("view.save_view@1".into()),
            V::Str(id.to_string()),
            V::Str(p.name.clone()),
            V::Str(p.viewport.clone()),
            V::Str(hash.to_string()),
        ]);
        let created = Some(digest(&to_canonical_bytes(&event).map_err(|_| Error::Malformed)?));
        let out = Saved { view_id: id.to_string(), digest: hash.to_string() };
        let element = NamedView { id, name: p.name, payload, digest: hash, thumbnail: None, created };
        self.store.views.insert(id, element.clone());
        self.store.record(Event::Save { viewport: p.viewport, element });
        Ok(out)
    }
    fn rename_view(&mut self, p: Rename) -> Result<ById, Error> {
        validate_name(&p.name)?;
        let id = parse_id(&p.view_id)?;
        self.store.views.get_mut(&id).ok_or(Error::UnknownView)?.name = p.name.clone();
        self.store.record(Event::Rename { id, name: p.name });
        Ok(ById { view_id: id.to_string() })
    }
    fn delete_view(&mut self, p: ById) -> Result<ById, Error> {
        let id = parse_id(&p.view_id)?;
        let element = self.store.views.remove(&id).ok_or(Error::UnknownView)?;
        self.store.record(Event::Delete { element });
        Ok(ById { view_id: id.to_string() })
    }
    fn list_views(&mut self, _p: ListParams) -> Result<Listing, Error> {
        Ok(Listing {
            views: self
                .store
                .views
                .values()
                .map(|v| Summary {
                    view_id: v.id.to_string(),
                    name: v.name.clone(),
                    digest: v.digest.to_string(),
                    created_entry: v.created.as_ref().map(ToString::to_string),
                })
                .collect(),
        })
    }
    fn restore_view(&mut self, p: Restore) -> Result<Restored, Error> {
        let viewport = p.viewport.unwrap_or_else(|| "main".into());
        let id = parse_id(&p.view_id)?;
        let element = self.store.views.get(&id).ok_or(Error::UnknownView)?;
        let (state, missing) = restore::resolved(element, self.refs)?;
        let restored = digest(&state.encode()?);
        match state {
            Payload::Single(s) => *self.store.viewports.get_mut(&viewport).ok_or(Error::UnknownViewport)? = *s,
            Payload::Layout { layout, viewports } => {
                self.store.viewports = viewports;
                self.store.layout = Some(layout);
            }
        }
        let out = Restored { view_state_digest: restored.to_string(), missing };
        self.store.record(Event::Restore { id, viewport, restored, missing_count: out.missing.len() });
        Ok(out)
    }
}
fn str_field(obj: &BTreeMap<String, V>, key: &str) -> Result<String, Error> {
    if let Some(V::Str(s)) = obj.get(key) {
        Ok(s.clone())
    } else {
        Err(Error::InvalidParams)
    }
}
fn row(view_id: String) -> V {
    V::Obj(BTreeMap::from([("view_id".into(), V::Str(view_id))]))
}

pub fn invoke_mcp(ctx: &mut Context<'_>, tool: &str, params: &V) -> Result<V, Error> {
    let V::Obj(o) = params else {
        return Err(Error::InvalidParams);
    };
    let id = || str_field(o, "view_id");
    let name = || str_field(o, "name");
    match tool {
        "view_save_view" if o.len() == 2 => {
            let saved = save_view(ctx, Save { viewport: str_field(o, "viewport")?, name: name()? })?;
            Ok(V::Obj(BTreeMap::from([
                ("view_id".into(), V::Str(saved.view_id)),
                ("digest".into(), V::Str(saved.digest)),
            ])))
        }
        "view_rename_view" if o.len() == 2 => {
            Ok(row(rename_view(ctx, Rename { view_id: id()?, name: name()? })?.view_id))
        }
        "view_delete_view" if o.len() == 1 => Ok(row(delete_view(ctx, ById { view_id: id()? })?.view_id)),
        "view_list_views" if o.is_empty() => {
            let list = list_views(ctx, ListParams {})?
                .views
                .into_iter()
                .map(|v| {
                    V::Obj(BTreeMap::from([
                        ("view_id".into(), V::Str(v.view_id)),
                        ("name".into(), V::Str(v.name)),
                        ("digest".into(), V::Str(v.digest)),
                        ("created_entry".into(), v.created_entry.map_or(V::Null, V::Str)),
                    ]))
                })
                .collect();
            Ok(V::Obj(BTreeMap::from([("views".into(), V::Arr(list))])))
        }
        "view_restore_view" if o.keys().all(|k| matches!(k.as_str(), "view_id" | "viewport")) => {
            let r = restore_view(
                ctx,
                Restore { view_id: id()?, viewport: o.get("viewport").map(|_| str_field(o, "viewport")).transpose()? },
            )?;
            let missing = r
                .missing
                .into_iter()
                .map(|m| V::Obj(BTreeMap::from([("kind".into(), V::Str(m.kind)), ("id".into(), V::Str(m.id))])))
                .collect();
            Ok(V::Obj(BTreeMap::from([
                ("view_state_digest".into(), V::Str(r.view_state_digest)),
                ("missing".into(), V::Arr(missing)),
            ])))
        }
        _ => Err(Error::InvalidParams),
    }
}

pub fn invoke_cli(ctx: &mut Context<'_>, args: &[&str]) -> Result<V, Error> {
    let [cmd, rest @ ..] = args.strip_prefix(&["fid", "view"]).unwrap_or(args) else {
        return Err(Error::InvalidParams);
    };
    let mut it = rest.iter();
    let mut obj = BTreeMap::new();
    while let Some(flag) = it.next() {
        let key = match *flag {
            "--json" => continue,
            "--name" => "name",
            "--view" | "--view-id" => "view_id",
            "--viewport" => "viewport",
            _ => return Err(Error::InvalidParams),
        };
        let val = it.next().ok_or(Error::InvalidParams)?;
        if obj.insert(key.to_owned(), V::Str((*val).into())).is_some() {
            return Err(Error::InvalidParams);
        }
    }
    invoke_mcp(ctx, &format!("view_{}", cmd.replace('-', "_")), &V::Obj(obj))
}
