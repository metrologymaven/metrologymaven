//! Transient, per-viewport highlight and proposal state. Callers supply the
//! monotonic clock, the authenticated principal and the active branch.
use crate::{
    camera::PrincipalKind,
    draw::*,
    named::Store,
    state::{TransparencyEntry, ViewState},
};
use fid_canon::CValue as V;
use fid_uuid::Uuid;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

pub const HIGHLIGHT: Rgb = [1., 0.62, 0.04];
pub const GHOST: Rgb = [0.25, 0.55, 1.];
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    UnknownViewport,
    UnknownBranch,
    InvalidParams,
    IdUnavailable,
}
#[derive(Debug, Clone, Default)]
pub struct Highlights(BTreeMap<String, BTreeMap<(Option<String>, Uuid), Entry>>);
#[derive(Debug, Clone)]
struct Entry {
    expires: Option<Duration>,
    label: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalLabel {
    pub entity: Uuid,
    pub render_id: u32,
    pub text: String,
}
pub struct Context<'a> {
    pub store: &'a Store,
    pub working: &'a Scene,
    pub branches: &'a BTreeMap<String, Scene>,
    pub principal: PrincipalKind,
    pub client: &'a str,
    pub branch: Option<&'a str>,
    pub now: Duration,
}
fn entity(v: &V) -> Result<Uuid, Error> {
    let V::Str(s) = v else { return Err(Error::InvalidParams) };
    Uuid::parse(s).map_err(|_| Error::InvalidParams)
}
fn contains(scene: &Scene, id: Uuid) -> bool {
    scene.meshes.iter().any(|m| m.entity == id) || scene.points.iter().any(|(e, _)| *e == id)
}
fn strings(ids: BTreeSet<Uuid>) -> V {
    V::Arr(ids.into_iter().map(|id| V::Str(id.to_string())).collect())
}

impl Highlights {
    pub fn close(&mut self, viewport: &str) {
        self.0.remove(viewport);
    }
    pub fn tick(&mut self, now: Duration) {
        self.0.retain(|_, entries| {
            entries.retain(|_, e| e.expires.is_none_or(|t| now < t));
            !entries.is_empty()
        });
    }
    pub fn count(&self, id: &str) -> usize {
        self.0.get(id).map_or(0, BTreeMap::len)
    }
    pub fn highlight(&mut self, ctx: &Context<'_>, params: &V) -> Result<V, Error> {
        let V::Obj(o) = params else { return Err(Error::InvalidParams) };
        let Some(V::Str(viewport)) = o.get("viewport") else { return Err(Error::UnknownViewport) };
        if !ctx.store.viewports.contains_key(viewport) {
            return Err(Error::UnknownViewport);
        }
        let mode = match o.get("mode") {
            None => "set",
            Some(V::Str(m)) if matches!(m.as_str(), "set" | "add" | "clear") => m,
            _ => return Err(Error::InvalidParams),
        };
        let expires = match o.get("expiry_s") {
            Some(V::Num(s)) if s.fract() == 0. && (0.0..=u32::MAX as f64).contains(s) => {
                Some(ctx.now.saturating_add(Duration::from_secs(*s as u64)))
            }
            None => None,
            _ => return Err(Error::InvalidParams),
        };
        let mut keys = BTreeSet::new();
        if let Some(v) = o.get("entities") {
            let V::Arr(list) = v else { return Err(Error::InvalidParams) };
            for v in list {
                keys.insert((None, entity(v)?));
            }
        }
        if let Some(v) = o.get("ghosts") {
            let V::Arr(rows) = v else { return Err(Error::InvalidParams) };
            for row in rows {
                let V::Obj(ghost) = row else { return Err(Error::InvalidParams) };
                let Some(V::Str(branch)) = ghost.get("branch") else { return Err(Error::InvalidParams) };
                keys.insert((Some(branch.clone()), entity(ghost.get("entity").ok_or(Error::InvalidParams)?)?));
            }
        }
        if let Some(v) = o.get("ghost") {
            keys.insert((Some(ctx.branch.ok_or(Error::UnknownBranch)?.to_owned()), entity(v)?));
        }
        if keys.len() > 100_000 {
            return Err(Error::InvalidParams);
        }
        let (mut found, mut missing) = (BTreeSet::new(), BTreeSet::new());
        let mut next = if mode == "add" { self.0.get(viewport).cloned().unwrap_or_default() } else { BTreeMap::new() };
        if mode != "clear" {
            for (branch, id) in keys {
                let scene = match &branch {
                    Some(name) => ctx.branches.get(name).ok_or(Error::UnknownBranch)?,
                    None => ctx.working,
                };
                if !contains(scene, id) {
                    missing.insert(id);
                    continue;
                }
                found.insert(id);
                let label = if ctx.principal == PrincipalKind::Agent {
                    Some(format!("proposal · {}", ctx.client))
                } else {
                    branch.as_ref().map(|name| format!("proposal · {name}"))
                };
                next.insert((branch, id), Entry { expires, label });
            }
        }
        self.0.insert(viewport.clone(), next);
        self.tick(ctx.now);
        Ok(V::Obj(BTreeMap::from([("resolved".into(), strings(found)), ("unresolved".into(), strings(missing))])))
    }
    /// The caller's ID-table adapter resolves (source, Ghost) in the branch
    /// scene. Only display copies receive the tint, opacity and derived IDs.
    pub fn compose(
        &mut self,
        ctx: &Context<'_>,
        viewport: &str,
        mut ghost_id: impl FnMut(&str, Uuid) -> Option<u32>,
    ) -> Result<(Scene, ViewState, Vec<ProposalLabel>), Error> {
        self.tick(ctx.now);
        let mut view = ctx.store.viewports.get(viewport).ok_or(Error::UnknownViewport)?.clone();
        let mut scene = ctx.working.clone();
        let mut labels = vec![];
        for ((branch, id), entry) in self.0.get(viewport).into_iter().flatten() {
            let (target, colour, derived) = if let Some(branch) = branch {
                let source = ctx.branches.get(branch).ok_or(Error::UnknownBranch)?;
                let rid = ghost_id(branch, *id).filter(|id| *id != 0).ok_or(Error::IdUnavailable)?;
                let mut ghost = Scene {
                    meshes: source.meshes.iter().filter(|m| m.entity == *id).cloned().collect(),
                    points: source.points.iter().filter(|p| p.0 == *id).cloned().collect(),
                    lines: vec![],
                };
                // Give the copy its own material key even when the entity also exists on the working head.
                let key = Uuid::from_u128((1u128 << 127) | u128::from(rid));
                for m in &mut ghost.meshes {
                    m.entity = key;
                    m.cap_id = None;
                }
                for (entity, _) in &mut ghost.points {
                    *entity = key;
                }
                scene.meshes.extend(ghost.meshes);
                scene.points.extend(ghost.points);
                view.transparency.retain(|v| v.entity != key);
                view.transparency.push(TransparencyEntry { entity: key, alpha: 0.55 });
                (key, GHOST, Some(rid))
            } else {
                (*id, HIGHLIGHT, None)
            };
            let mut ids = BTreeSet::new();
            // A highlighted body shows no comparison, so no lines of what it was compared with.
            scene.lines.retain(|l| l.entity != target);
            for mesh in scene.meshes.iter_mut().filter(|m| m.entity == target) {
                mesh.mode = MeshDisplayMode::Shaded;
                for t in &mut mesh.triangles {
                    if let Some(rid) = derived {
                        t.id[0] = rid;
                    }
                    t.colour = colour;
                    // A highlight is no data of the element.
                    t.paint = Paint::Lit;
                    ids.insert(t.id[0]);
                }
            }
            for (_, points) in scene.points.iter_mut().filter(|p| p.0 == target) {
                for p in points {
                    if let Some(rid) = derived {
                        p.id[0] = rid;
                    }
                    p.colour = colour;
                    ids.insert(p.id[0]);
                }
            }
            if let Some(text) = &entry.label {
                for render_id in ids {
                    labels.push(ProposalLabel { entity: *id, render_id, text: text.clone() });
                }
            }
        }
        Ok((scene, view, labels))
    }
    pub fn invoke_cli(&mut self, ctx: &Context<'_>, args: &[&str]) -> Result<V, Error> {
        let Some(args) = args.strip_prefix(&["fid", "view", "highlight"]) else { return Err(Error::InvalidParams) };
        let mut o = BTreeMap::new();
        let mut it = args.iter();
        while let Some(f) = it.next() {
            if *f == "--json" {
                continue;
            }
            let v = *it.next().ok_or(Error::InvalidParams)?;
            let (k, v) = match *f {
                "--entities" => ("entities", V::Arr(v.split(',').map(|id| V::Str(id.into())).collect())),
                "--expiry-s" => ("expiry_s", V::Num(v.parse::<u32>().map_err(|_| Error::InvalidParams)?.into())),
                "--mode" => ("mode", V::Str(v.into())),
                "--ghost" => ("ghost", V::Str(v.into())),
                "--viewport" => ("viewport", V::Str(v.into())),
                _ => return Err(Error::InvalidParams),
            };
            if o.insert(k.into(), v).is_some() {
                return Err(Error::InvalidParams);
            }
        }
        self.highlight(ctx, &V::Obj(o))
    }
}
