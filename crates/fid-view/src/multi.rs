//! Synchronous, journaled layout changes. Ratios are decimal strings so a
//! save/restore round trip preserves every digit authored by the user.
use crate::{
    draw::{dot, sub, unit},
    named::{Event, Payload, Store},
    state::{Camera, ViewState},
};
use fid_canon::CValue as V;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

type Object = BTreeMap<String, V>;
pub type Branches = BTreeMap<String, Digest>;
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    RatioOutOfRange,
    UnknownViewport,
    TooManyViewports,
    UnknownBranch,
    InvalidLayout,
    InvalidCamera,
}
fn s(v: &str) -> V {
    V::Str(v.into())
}
fn obj<const N: usize>(items: [(&str, V); N]) -> V {
    V::Obj(items.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn text(v: Option<&V>) -> Result<&str, Error> {
    if let Some(V::Str(v)) = v {
        Ok(v)
    } else {
        Err(Error::InvalidLayout)
    }
}
fn strings(keys: &[String]) -> V {
    V::Arr(keys.iter().cloned().map(V::Str).collect())
}
fn ratio_valid(r: &str) -> bool {
    let Some(frac) = r.strip_prefix("0.") else { return false };
    matches!(frac.as_bytes().first(), Some(b'1'..=b'9'))
        && frac.len() <= 64
        && frac.bytes().all(|c| c.is_ascii_digit())
        && (!frac.starts_with('9') || frac.bytes().skip(1).all(|c| c == b'0'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    Single,
    Quad,
    Split { vertical: bool, ratio: String, a: Box<Layout>, b: Box<Layout> },
}
impl Layout {
    fn parse(v: &V, depth: u8) -> Result<Self, Error> {
        if depth > 7 {
            return Err(Error::TooManyViewports);
        }
        match v {
            V::Str(k) if k == "single" => Ok(Self::Single),
            V::Str(k) if k == "quad" => Ok(Self::Quad),
            V::Str(k) if k == "split" => Ok(Self::split("0.5")),
            V::Obj(o) if o.len() == 4 => {
                let vertical = match text(o.get("dir"))? {
                    "H" => false,
                    "V" => true,
                    _ => return Err(Error::InvalidLayout),
                };
                let ratio = text(o.get("ratio"))?;
                if !ratio_valid(ratio) {
                    return Err(Error::RatioOutOfRange);
                }
                let child = |k| Self::parse(o.get(k).ok_or(Error::InvalidLayout)?, depth + 1).map(Box::new);
                Ok(Self::Split { vertical, ratio: ratio.into(), a: child("a")?, b: child("b")? })
            }
            _ => Err(Error::InvalidLayout),
        }
    }
    pub fn split(ratio: &str) -> Self {
        Self::Split { vertical: false, ratio: ratio.into(), a: Box::new(Self::Single), b: Box::new(Self::Single) }
    }
    fn count(&self) -> usize {
        match self {
            Self::Single => 1,
            Self::Quad => 4,
            Self::Split { a, b, .. } => a.count() + b.count(),
        }
    }
    pub fn value(&self) -> V {
        match self {
            Self::Single => s("single"),
            Self::Quad => s("quad"),
            Self::Split { vertical, ratio, a, b } => obj([
                ("dir", s(if *vertical { "V" } else { "H" })),
                ("ratio", s(ratio)),
                ("a", a.value()),
                ("b", b.value()),
            ]),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncGroup {
    pub group: Vec<String>,
    pub rotation_only: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ViewportLayout {
    pub tree: Layout,
    pub viewports: BTreeMap<String, ViewState>,
    pub sync: Vec<SyncGroup>,
    /// Labels are data, for literal display only.
    pub bindings: BTreeMap<String, String>,
}
fn ids(count: usize) -> Vec<String> {
    (1..=count).map(|i| if i == 1 { "main".into() } else { format!("v{i}") }).collect()
}
fn groups(mode: Option<&V>, names: &[String]) -> Result<Vec<SyncGroup>, Error> {
    let mut used = BTreeSet::new();
    let mut out = vec![];
    let mut add = |group: Vec<String>, mode: &str| -> Result<(), Error> {
        if group.is_empty() || group.iter().any(|id| !names.contains(id) || !used.insert(id.clone())) {
            return Err(Error::UnknownViewport);
        }
        let rotation_only = match mode {
            "rotation" => true,
            "full" => false,
            _ => return Err(Error::InvalidLayout),
        };
        out.push(SyncGroup { group, rotation_only });
        Ok(())
    };
    match mode {
        Some(V::Str(mode)) => add(names.to_vec(), mode)?,
        Some(V::Arr(rows)) => {
            for row in rows {
                let V::Obj(o) = row else { return Err(Error::InvalidLayout) };
                let Some(V::Arr(group)) = o.get("group") else { return Err(Error::InvalidLayout) };
                let keys = group.iter().map(|v| text(Some(v)).map(str::to_owned)).collect::<Result<_, _>>()?;
                add(keys, text(o.get("mode"))?)?;
            }
        }
        None => (),
        _ => return Err(Error::InvalidLayout),
    }
    Ok(out)
}
impl ViewportLayout {
    pub fn from_params(current: &Store, params: &V, heads: &Branches) -> Result<Self, Error> {
        Self::parse(current, params, |name| heads.contains_key(name))
    }
    fn parse(current: &Store, params: &V, branch_exists: impl Fn(&str) -> bool) -> Result<Self, Error> {
        let V::Obj(args) = params else { return Err(Error::InvalidLayout) };
        let tree = Layout::parse(args.get("layout").ok_or(Error::InvalidLayout)?, 0)?;
        if tree.count() > 8 {
            return Err(Error::TooManyViewports);
        }
        let names = ids(tree.count());
        let first = current.viewports.get("main").ok_or(Error::UnknownViewport)?;
        let viewports =
            names.iter().map(|id| (id.clone(), current.viewports.get(id).unwrap_or(first).clone())).collect();
        let sync = groups(args.get("sync"), &names)?;
        let mut bindings = BTreeMap::new();
        if let Some(v) = args.get("bindings") {
            let V::Arr(rows) = v else { return Err(Error::InvalidLayout) };
            for row in rows {
                let V::Obj(o) = row else { return Err(Error::InvalidLayout) };
                let id = text(o.get("viewport"))?;
                if !names.iter().any(|n| n == id) || bindings.insert(id.into(), text(o.get("source"))?.into()).is_some()
                {
                    return Err(Error::UnknownViewport);
                }
            }
        }
        for name in names {
            let source = bindings.entry(name).or_insert_with(|| "working".to_string());
            if source != "working" && !branch_exists(source) && Digest::parse(source).is_err() {
                return Err(Error::UnknownBranch);
            }
        }
        Ok(Self { tree, viewports, sync, bindings })
    }
    pub fn labels(&self, heads: &Branches) -> Result<BTreeMap<String, String>, Error> {
        self.bindings
            .iter()
            .map(|(id, source)| {
                let label = if let Some(head) = heads.get(source) {
                    format!("{source} {}", head.as_str())
                } else if Digest::parse(source).is_ok() {
                    format!("entry {source}")
                } else {
                    return Err(Error::UnknownBranch);
                };
                Ok((id.clone(), label))
            })
            .collect()
    }
    pub fn set_camera(&mut self, id: &str, camera: Camera) -> Result<(), Error> {
        let mut next = self.viewports.clone();
        next.get_mut(id).ok_or(Error::UnknownViewport)?.camera = camera;
        let direction = unit(sub(camera.eye_m, camera.target_m));
        for group in &self.sync {
            if !group.group.iter().any(|n| n == id) {
                continue;
            }
            for other in &group.group {
                if other == id {
                    continue;
                }
                let target = &mut next.get_mut(other).ok_or(Error::UnknownViewport)?.camera;
                if group.rotation_only {
                    let offset = sub(target.eye_m, target.target_m);
                    let distance = dot(offset, offset).sqrt();
                    target.eye_m = std::array::from_fn(|k| target.target_m[k] + direction[k] * distance);
                    target.up = camera.up;
                } else {
                    *target = camera
                }
            }
        }
        for state in next.values() {
            state.validate().map_err(|_| Error::InvalidCamera)?;
        }
        self.viewports = next;
        Ok(())
    }
    fn metadata(&self) -> V {
        let sync = V::Arr(
            self.sync
                .iter()
                .map(|g| {
                    obj([("group", strings(&g.group)), ("mode", s(if g.rotation_only { "rotation" } else { "full" }))])
                })
                .collect(),
        );
        let bindings =
            V::Arr(self.bindings.iter().map(|(id, src)| obj([("viewport", s(id)), ("source", s(src))])).collect());
        obj([("layout", self.tree.value()), ("sync", sync), ("bindings", bindings), ("schema", V::Num(1.))])
    }
    pub fn bytes(&self) -> Result<Vec<u8>, Error> {
        Payload::Layout { layout: self.metadata(), viewports: self.viewports.clone() }
            .encode()
            .map_err(|_| Error::InvalidLayout)
    }
    pub fn current(store: &Store, heads: &Branches) -> Result<Self, Error> {
        let metadata = store.layout.as_ref().ok_or(Error::InvalidLayout)?;
        let result = Self::from_params(store, metadata, heads)?;
        if result.metadata() != *metadata || result.viewports != store.viewports {
            return Err(Error::InvalidLayout);
        }
        Ok(result)
    }
    fn commit(self, store: &mut Store) -> Result<V, Error> {
        let bytes = self.bytes()?;
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        let result = obj([("layout_digest", s(digest.as_str())), ("viewports", strings(&ids(self.tree.count())))]);
        store.layout = Some(self.metadata());
        store.viewports = self.viewports;
        store.record(Event::Layout { bytes, digest });
        Ok(result)
    }
}

pub fn set_viewports(store: &mut Store, p: &V, heads: &Branches) -> Result<V, Error> {
    ViewportLayout::from_params(store, p, heads)?.commit(store)
}
pub(crate) fn replay(store: &mut Store, bytes: &[u8]) -> Result<V, Error> {
    let Payload::Layout { layout, viewports } = Payload::decode(bytes).map_err(|_| Error::InvalidLayout)? else {
        return Err(Error::InvalidLayout);
    };
    // Recorded symbolic bindings were resolved when the layout was committed.
    // Do not consult today's branch list during exact replay.
    let next = ViewportLayout::parse(store, &layout, |_| true)?;
    if next.viewports != viewports || next.bytes()? != bytes {
        return Err(Error::InvalidLayout);
    }
    next.commit(store)
}
pub fn invoke_cli(store: &mut Store, args: &[&str], heads: &Branches) -> Result<V, Error> {
    let Some(args) = args.strip_prefix(&["fid", "view", "set-viewports"]) else { return Err(Error::InvalidLayout) };
    let mut params = Object::new();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if *flag == "--json" {
            continue;
        }
        let key = match *flag {
            "--layout" => "layout",
            "--sync" => "sync",
            "--bindings" => "bindings",
            _ => return Err(Error::InvalidLayout),
        };
        let v = *it.next().ok_or(Error::InvalidLayout)?;
        let value = if v.starts_with(['{', '[']) {
            fid_canon::parse_with_limits(v.as_bytes(), 65536, 20).map_err(|_| Error::InvalidLayout)?
        } else {
            s(v)
        };
        if params.insert(key.into(), value).is_some() {
            return Err(Error::InvalidLayout);
        }
    }
    set_viewports(store, &V::Obj(params), heads)
}
