//! Read-only adapters for shell, CLI and MCP. Recorded activity retains the
//! inputs separately from the semantic return value.
use super::*;
use fid_bus::{
    error::{BusError, Detail, ValidationReason},
    handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
};
use fid_replay::ReplayOutcome;
pub use fid_view_defs::pick::command_defs;
use std::{
    collections::BTreeSet,
    sync::{Arc, RwLock},
};

#[derive(Default)]
pub struct Session {
    pub frames: BTreeMap<String, Frame>,
    pub saved_views: BTreeMap<String, ViewState>,
    pub targets: Targets,
    /// What a readout says of an element beside its place.
    pub about: BTreeMap<Uuid, readout::About>,
}
fn key<'a>(v: &'a V, k: &str) -> Option<&'a V> {
    if let V::Obj(o) = v {
        o.get(k)
    } else {
        None
    }
}
fn text(v: Option<&V>) -> Result<&str, Error> {
    if let Some(V::Str(s)) = v {
        Ok(s)
    } else {
        Err(Error::InvalidParams)
    }
}
fn number(v: Option<&V>) -> Result<u32, Error> {
    if let Some(V::Num(n)) = v {
        if n.fract() == 0. && (0.0..=u32::MAX as f64).contains(n) {
            return Ok(*n as u32);
        }
    }
    Err(Error::InvalidParams)
}
fn polygon(v: Option<&V>) -> Result<Vec<lasso::Pixel>, Error> {
    let Some(V::Arr(rows)) = v else { return Err(Error::InvalidParams) };
    rows.iter()
        .map(|pair| {
            let V::Arr(p) = pair else { return Err(Error::InvalidParams) };
            let [V::Num(x), V::Num(y)] = p.as_slice() else { return Err(Error::InvalidParams) };
            Ok((*x, *y))
        })
        .collect()
}
impl Session {
    pub fn pick(&self, view: &str, x: u32, y: u32, area: Neighbourhood) -> Result<Option<PickHit>, Error> {
        self.frames.get(view).ok_or(Error::UnknownView)?.pick_point(&self.targets, x, y, area)
    }
    fn readout(&self, p: &V) -> Result<V, Error> {
        let id = Uuid::parse(text(key(p, "entity"))?).map_err(|_| Error::UnknownEntity)?;
        let (target, about) = self.targets.get(&id).zip(self.about.get(&id)).ok_or(Error::UnknownEntity)?;
        let at = match (key(p, "index"), key(p, "point_m")) {
            (Some(i), None) => readout::At::Index(number(Some(i))?.into()),
            (None, Some(V::Arr(xyz))) => {
                let [V::Num(x), V::Num(y), V::Num(z)] = xyz.as_slice() else { return Err(Error::InvalidParams) };
                readout::At::Point([*x, *y, *z])
            }
            _ => return Err(Error::InvalidParams),
        };
        if key(p, "frame").is_some_and(|f| *f != V::Str(about.frame.0.clone())) {
            return Err(Error::UnknownFrame);
        }
        let unit = key(p, "unit").map_or(Ok("mm"), |u| text(Some(u)))?;
        readout::readout(id, target, about, at, unit)
    }
    pub fn invoke_mcp(&self, tool: &str, p: &V) -> Result<V, Error> {
        if tool == "view_get_readout" {
            return self.readout(p);
        }
        let view = text(key(p, "view"))?;
        match tool {
            "view_pick_point" => {
                if let Some(snap) = key(p, "snap") {
                    if !text(Some(snap))?.eq_ignore_ascii_case("none") {
                        return Err(Error::UnsupportedSnap);
                    }
                }
                let area = match key(p, "neighbourhood") {
                    None => Neighbourhood::One,
                    Some(v) => match text(Some(v))? {
                        "one" | "One" | "1" => Neighbourhood::One,
                        "five" | "Five" | "5" => Neighbourhood::Five,
                        _ => return Err(Error::InvalidParams),
                    },
                };
                let hit = self.pick(view, number(key(p, "x"))?, number(key(p, "y"))?, area)?;
                Ok(hit.map_or_else(|| V::Obj(BTreeMap::new()), PickHit::value))
            }
            "view_resolve_lasso" => {
                let state = self
                    .frames
                    .get(view)
                    .map(|f| &f.view)
                    .or_else(|| self.saved_views.get(view))
                    .ok_or(Error::UnknownView)?;
                let visible = |id| fid_view_state::draw::opacity(state, id) > 0.;
                let ids: BTreeSet<_> = match key(p, "targets") {
                    None => self.targets.keys().copied().filter(|&id| visible(id)).collect(),
                    Some(V::Arr(rows)) => rows
                        .iter()
                        .map(|v| Uuid::parse(text(Some(v))?).map_err(|_| Error::UnknownEntity))
                        .collect::<Result<_, _>>()?,
                    _ => return Err(Error::InvalidParams),
                };
                let mode = match text(key(p, "mode"))? {
                    "through" => fid_geo_sel::ResolveMode::Through,
                    "visible" => fid_geo_sel::ResolveMode::visible_default(),
                    _ => return Err(Error::InvalidParams),
                };
                let path = polygon(key(p, "polygon"))?;
                let shape = match key(p, "shape") {
                    Some(V::Str(s)) if s == "rectangle" && path.len() == 2 => lasso::Shape::Rectangle(path[0], path[1]),
                    Some(V::Str(s)) if s == "brush" => {
                        let Some(V::Num(radius)) = key(p, "radius") else { return Err(Error::InvalidParams) };
                        lasso::Shape::Brush { centres: path, radius: *radius }
                    }
                    None => lasso::Shape::Polygon(path),
                    Some(V::Str(s)) if s == "polygon" => lasso::Shape::Polygon(path),
                    _ => return Err(Error::InvalidParams),
                };
                let mut q = lasso::LassoQuery::new(state, shape, mode, ids)?;
                if matches!(mode, fid_geo_sel::ResolveMode::Visible { .. }) {
                    q = q.with_occluders(self.targets.keys().copied().filter(|&id| visible(id)).collect())?;
                }
                let rows = q
                    .resolve(&self.targets)?
                    .into_iter()
                    .map(|r| {
                        let mut row = BTreeMap::from([
                            ("entity".into(), V::Str(r.entity.to_string())),
                            ("domain".into(), V::Str(r.domain.as_str().into())),
                            ("count".into(), V::Num(r.count as f64)),
                            ("digest".into(), V::Str(r.digest.to_string())),
                        ]);
                        if let Some(indices) = r.indices {
                            row.insert(
                                "indices".into(),
                                V::Arr(indices.into_iter().map(|i| V::Num(i as f64)).collect()),
                            );
                        }
                        V::Obj(row)
                    })
                    .collect();
                Ok(V::Obj(BTreeMap::from([("query".into(), q.value()), ("results".into(), V::Arr(rows))])))
            }
            _ => Err(Error::InvalidParams),
        }
    }
    pub fn replay(&self, tool: &str, params: &V, expected: &V) -> ReplayOutcome {
        if self.invoke_mcp(tool, params).as_ref() == Ok(expected) {
            ReplayOutcome::Identical
        } else {
            ReplayOutcome::Divergent
        }
    }
    pub fn invoke_cli(&self, args: &[&str]) -> Result<V, Error> {
        let ["fid", "view", cmd, rest @ ..] = args else { return Err(Error::InvalidParams) };
        let mut o = BTreeMap::new();
        let mut it = rest.iter();
        while let Some(flag) = it.next() {
            if *flag == "--json" {
                continue;
            }
            let key = flag.strip_prefix("--").ok_or(Error::InvalidParams)?;
            let raw = *it.next().ok_or(Error::InvalidParams)?;
            let v = match key {
                "view" | "snap" | "mode" | "neighbourhood" | "shape" | "entity" | "frame" | "field" | "unit" => {
                    V::Str(raw.into())
                }
                "x" | "y" | "radius" | "index" => V::Num(raw.parse().map_err(|_| Error::InvalidParams)?),
                "targets" => V::Arr(raw.split(',').map(|s| V::Str(s.into())).collect()),
                "point-m" => {
                    let xyz: Result<_, _> = raw.split(',').map(|x| x.parse().map(V::Num)).collect();
                    V::Arr(xyz.map_err(|_| Error::InvalidParams)?)
                }
                "polygon" if *cmd == "resolve-lasso" => {
                    // The generated CLI reads approved handles before dispatch.
                    // This in-memory adapter accepts inline JSON only.
                    fid_canon::parse_with_limits(raw.as_bytes(), 524288, 4).map_err(|_| Error::InvalidParams)?
                }
                _ => return Err(Error::InvalidParams),
            };
            if o.insert(key.replace('-', "_"), v).is_some() {
                return Err(Error::InvalidParams);
            }
        }
        self.invoke_mcp(&format!("view_{}", cmd.replace('-', "_")), &V::Obj(o))
    }
}
fn invalid(error: Error) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(&format!("{error:?}")))
}
struct Adapter {
    session: Arc<RwLock<Session>>,
    tool: String,
}
impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|r| r.0)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let session = self.session.read().map_err(|_| invalid(Error::StaleFrame))?;
        let result = session.invoke_mcp(&self.tool, p.value()).map_err(invalid)?;
        Ok((vec![], Some(result)))
    }
}
pub fn register(set: &mut HandlerSet, session: Arc<RwLock<Session>>) -> Result<(), BusError> {
    for def in command_defs().map_err(|_| invalid(Error::InvalidParams))? {
        let tool = def.id.replace('.', "_");
        set.register(def, Box::new(Adapter { session: session.clone(), tool }))?;
    }
    Ok(())
}
