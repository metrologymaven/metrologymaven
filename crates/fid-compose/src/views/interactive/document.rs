//! The entities of a revision as the filters and layers of a view see them.
use super::*;
use fid_view::visib::model::{needs, visible_entities, EntityFacts};
use std::collections::BTreeSet;

struct Row {
    id: Uuid,
    kind: String,
    name: String,
    status: &'static str,
    tags: Vec<String>,
    bounds: Option<[[f64; 3]; 2]>,
    /// Its saved visibility flag is off (`project.set_visibility@1`), so no view shows it.
    off: bool,
}

impl Row {
    fn facts(&self) -> EntityFacts<'_> {
        EntityFacts {
            id: self.id,
            kind: &self.kind,
            status: self.status,
            name: &self.name,
            tags: &self.tags,
            bounds: self.bounds,
        }
    }
}

/// Every element of the project, and every cloud and mesh made by a scan command, which the
/// element list does not have.
pub(super) struct Document(Vec<Row>);

fn member<'a>(v: &'a CValue, key: &str) -> Result<&'a CValue, BusError> {
    let CValue::Obj(o) = v else { return Err(invalid("InvalidElement")) };
    o.get(key).ok_or_else(|| invalid("InvalidElement"))
}
/// Text, plain or marked as untrusted.
fn words(v: &CValue) -> Result<String, BusError> {
    match v {
        CValue::Str(s) => Ok(s.clone()),
        CValue::Obj(_) => words(member(v, "text")?),
        _ => Err(invalid("InvalidElement")),
    }
}

impl Document {
    /// Reads the entities. The tags and the bounds are read only for the views that ask for them.
    pub fn read(
        state: &dyn StateView,
        namespace: Uuid,
        ctx: &HandlerCtx,
        geometry: &BTreeMap<Uuid, GeometryElement>,
        views: &[&ViewState],
    ) -> Result<Self, HandlerError> {
        let wanted = views.iter().map(|v| needs(v)).fold((false, false), |a, b| (a.0 || b.0, a.1 || b.1));
        let bounds = |id: &Uuid| -> Result<_, BusError> {
            let Some(element) = geometry.get(id).filter(|_| wanted.1) else { return Ok(None) };
            let b = element.aabb().map_err(|_| invalid("InvalidGeometry"))?;
            Ok(Some([b.min(), b.max()]))
        };
        let mut rows = Vec::new();
        let mut params = CValue::Obj(BTreeMap::new());
        loop {
            let page = fid_project_cmd::query::list_result(state, &params, namespace)?;
            let CValue::Arr(list) = member(&page, "elements")? else { return Err(invalid("InvalidElement").into()) };
            for row in list {
                if ctx.cancel().is_cancelled() {
                    return Err(HandlerError::Cancelled);
                }
                let key = words(member(row, "id")?)?;
                let id = Uuid::parse(&key).map_err(|_| invalid("InvalidElement"))?;
                let mut tags = Vec::new();
                if wanted.0 {
                    let one = CValue::Obj(BTreeMap::from([("id".into(), CValue::Str(key))]));
                    let detail = fid_project_cmd::query::describe_result(state, &one)?;
                    if let CValue::Arr(list) = member(&detail, "tags")? {
                        tags = list.iter().map(words).collect::<Result<_, _>>()?;
                    }
                }
                rows.push(Row {
                    id,
                    kind: words(member(row, "type")?)?,
                    name: words(member(row, "name")?)?,
                    // No element carries a decision yet: it is out of date or not evaluated.
                    status: if words(member(row, "state")?)? == "outdated" { "stale" } else { "not_evaluated" },
                    tags,
                    bounds: bounds(&id)?,
                    off: *member(row, "visible")? != CValue::Bool(true),
                });
            }
            let next = member(&page, "next")?;
            if *next == CValue::Null {
                break;
            }
            if let CValue::Obj(o) = &mut params {
                o.insert("page_token".into(), next.clone());
            }
        }
        let listed: BTreeSet<Uuid> = rows.iter().map(|r| r.id).collect();
        for (id, element) in geometry.iter().filter(|(id, _)| !listed.contains(id)) {
            let kind = match element {
                GeometryElement::Mesh(_) => "scan.mesh",
                _ => "scan.cloud",
            };
            let bounds = bounds(id)?;
            rows.push(Row {
                id: *id,
                kind: kind.into(),
                name: String::new(),
                status: "not_evaluated",
                tags: vec![],
                bounds,
                off: false,
            });
        }
        Ok(Self(rows))
    }

    pub fn facts(&self) -> Vec<EntityFacts<'_>> {
        self.0.iter().map(Row::facts).collect()
    }

    /// The entities that a view does not show, with their types.
    pub fn hidden(&self, view: &ViewState) -> BTreeMap<Uuid, String> {
        let shown: BTreeSet<Uuid> = visible_entities(view, self.facts()).into_iter().collect();
        let hidden = self.0.iter().filter(|r| r.off || !shown.contains(&r.id));
        hidden.map(|r| (r.id, r.kind.clone())).collect()
    }
    pub fn visible_count(&self, view: &ViewState) -> usize {
        self.0.len() - self.hidden(view).len()
    }
}
