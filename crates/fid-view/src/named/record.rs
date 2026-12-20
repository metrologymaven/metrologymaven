//! Canonical domain events for an active Record Journal head. Saving embeds
//! the captured bytes so opening a project never re-reads a live camera.
use super::*;

fn state_value(bytes: &[u8]) -> Result<V, Error> {
    parse_with_limits(bytes, export::MAX_BYTES, 24).map_err(|_| Error::Malformed)
}
fn payload(v: &V, expected: &str) -> Result<(Payload, Vec<u8>), Error> {
    let raw = to_canonical_bytes(v).map_err(|_| Error::Malformed)?;
    if digest(&raw).as_str() != expected {
        return Err(Error::DigestMismatch);
    }
    Ok((Payload::decode(&raw)?, raw))
}
impl Store {
    /// Build one record after a successful operation against an isolated copy.
    pub fn operation(&self) -> Result<(&'static str, V), Error> {
        let event = self.journal.last().ok_or(Error::Malformed)?;
        let mut body = BTreeMap::new();
        let (kind, id) = match event {
            Event::Layout { .. } => return Err(Error::InvalidParams),
            Event::Save { viewport, element } => {
                body.insert("name".into(), V::Str(element.name.clone()));
                body.insert("viewport".into(), V::Str(viewport.clone()));
                body.insert("digest".into(), V::Str(element.digest.to_string()));
                body.insert("state".into(), state_value(&element.payload)?);
                ("NamedViewSaved", element.id)
            }
            Event::Rename { id, name } => {
                body.insert("name".into(), V::Str(name.clone()));
                ("NamedViewRenamed", *id)
            }
            Event::Delete { element } => {
                body.insert("name".into(), V::Str(element.name.clone()));
                body.insert("digest".into(), V::Str(element.digest.to_string()));
                body.insert("state".into(), state_value(&element.payload)?);
                ("NamedViewDeleted", element.id)
            }
            Event::Restore { id, viewport, restored, missing_count } => {
                let bytes = if self.layout.is_some() && !self.viewports.contains_key(viewport) {
                    let id = self.viewports.keys().next().ok_or(Error::UnknownViewport)?;
                    self.capture(id)?.encode()?
                } else {
                    self.capture(viewport)?.encode()?
                };
                if digest(&bytes) != *restored {
                    return Err(Error::DigestMismatch);
                }
                body.insert("viewport".into(), V::Str(viewport.clone()));
                body.insert("state".into(), state_value(&bytes)?);
                body.insert("digest".into(), V::Str(restored.to_string()));
                body.insert("missing_count".into(), V::Str(missing_count.to_string()));
                ("NamedViewRestored", *id)
            }
        };
        body.insert("view_id".into(), V::Str(id.to_string()));
        Ok((kind, V::Obj(body)))
    }

    /// Apply verified events from the revision path, keeping a deleted element
    /// recoverable through the journal's head-move mechanism. No new ID draw.
    pub fn fold_operation(&mut self, kind: &str, body: &V, entry: Digest) -> Result<(), Error> {
        let V::Obj(o) = body else { return Err(Error::Malformed) };
        let text = |key: &str| match o.get(key) {
            Some(V::Str(value)) => Ok(value.as_str()),
            _ => Err(Error::Malformed),
        };
        let id = Uuid::parse(text("view_id")?).map_err(|_| Error::InvalidId)?;
        if !valid_id(id) {
            return Err(Error::InvalidId);
        }
        let data = || payload(o.get("state").ok_or(Error::Malformed)?, text("digest")?);
        match kind {
            "NamedViewSaved" => {
                let name = text("name")?;
                validate_name(name)?;
                if self.views.contains_key(&id) || self.views.len() >= export::MAX_VIEWS {
                    return Err(Error::InvalidId);
                }
                let (_, payload) = data()?;
                let element = NamedView {
                    id,
                    name: name.into(),
                    digest: digest(&payload),
                    payload,
                    thumbnail: None,
                    created: Some(entry),
                };
                self.views.insert(id, element);
            }
            "NamedViewRenamed" => {
                let name = text("name")?;
                validate_name(name)?;
                self.views.get_mut(&id).ok_or(Error::UnknownView)?.name = name.into();
            }
            "NamedViewDeleted" => {
                let old = self.views.get(&id).ok_or(Error::UnknownView)?;
                if old.payload != data()?.1 || old.name != text("name")? {
                    return Err(Error::DigestMismatch);
                }
                self.views.remove(&id);
            }
            "NamedViewRestored" => {
                if !self.views.contains_key(&id) {
                    return Err(Error::UnknownView);
                }
                match data()?.0 {
                    Payload::Single(state) => {
                        let viewport = text("viewport")?;
                        ViewportId::new(viewport).map_err(|_| Error::UnknownViewport)?;
                        self.viewports.insert(viewport.into(), *state);
                    }
                    Payload::Layout { layout, viewports } => {
                        self.layout = Some(layout);
                        self.viewports = viewports;
                    }
                }
            }
            _ => return Err(Error::Malformed),
        }
        Ok(())
    }
}
