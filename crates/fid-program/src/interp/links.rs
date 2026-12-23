//! Which elements a program works on (decision D-080).
//!
//! A recorded step stores its arguments exactly as they were journaled, so a later step names what
//! an earlier one made by the ID it got in the recording. A new run makes new elements. Sent as it
//! is, the recorded ID would name the recorded part: the run would succeed, on the wrong part. So
//! every identity in a program is one of two things, and `program.check@1` refuses any other:
//!
//! - **linked**: `meta.recorded_elements` says which step makes it and where in the events of that
//!   step's entry it is. Once the step has run, the identity is replaced by the one at that place.
//! - **shared**: `meta.shared_elements` lists it, or the name an argument gives instead
//!   ([`crate::refs::NAMED`]). A person said that every run uses this very
//!   element, for example the nominal.
//!
//! ```text
//! "recorded_elements": {"<recorded identity>": {"counts": [1, 2], "event": "import.mesh_3mf@1",
//!                       "path": "/0/body/record/entities/1", "step": "<step_id>"}}
//! "shared_elements": ["<identity or name>", ..]
//! ```
//!
//! `path` is a JSON Pointer into the list of the entry's events, `event` the type of that event,
//! and `counts` the length of every list on the way. A run whose step gives another type or another
//! length stops there: the second of two meshes means nothing in a file with three.
//!
//! An **identity** is a UUID, 32 hexadecimal digits (a frame) or a `sha256:` digest ([`identities`]);
//! all zeros is the world frame of every project and no identity.
//! Only a whole string is replaced, at any nesting of a literal; object keys, parts of strings and
//! expression sources are not, so an identity there must be shared.

use crate::fmt::{Opaque, Uuid7};
use crate::stage::{RecordedStage, RECORDED_STAGE};
use fid_canon::CValue;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The `meta` key of the links.
pub const RECORDED_ELEMENTS: &str = "recorded_elements";
/// The `meta` key of the files that go from one step to another.
pub const RECORDED_FILES: &str = "recorded_files";
/// The `meta` key of the shared identities.
pub const SHARED_ELEMENTS: &str = "shared_elements";
/// The `meta` key of the digests of the shared files, by handle.
pub const SHARED_FILES: &str = "shared_files";
/// Most links, and most shared identities, of one program.
pub const MAX_LINKS: usize = 10_000;
/// Longest shared identity or name, in bytes.
pub const MAX_SHARED_BYTES: usize = 4096;

/// Where a run finds the identity that takes a recorded one's place (module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub step: Uuid7,
    pub event: String,
    pub path: String,
    pub counts: Vec<usize>,
}

/// A file that a step reads and an earlier one writes, by the handles of the recording. The step
/// reads the file of its own run only while the earlier one still writes `target`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLink {
    pub step: Uuid7,
    pub param: String,
    pub target: String,
}

/// What a program's `meta` says about the elements it names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Elements {
    /// By recorded identity.
    pub linked: BTreeMap<String, Link>,
    pub shared: BTreeSet<String>,
    /// The stage the steps were recorded in (decision D-099).
    pub stage: Option<RecordedStage>,
    /// Files that go from one step to another, by the handle that is read.
    pub files: BTreeMap<String, FileLink>,
    /// The content of each shared file, as it was when a person shared it: a run refuses another.
    pub pins: BTreeMap<String, Digest>,
}

// ------------------------------------------------------------------ identities

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36 && s.split('-').map(str::len).eq([8, 4, 4, 4, 12]) && s.split('-').all(|p| hex(p, p.len()))
}

/// The identities in one text, in lower case: a digest with its `sha256:`. They are found inside a
/// word too, as in `scan-<uuid>-old`.
fn in_text(s: &str, out: &mut BTreeSet<String>) {
    // The nil identity is the world frame of every project, so it is no element.
    let nil = |t: &str| t.bytes().all(|b| matches!(b, b'0' | b'-'));
    for word in s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).filter(|t| t.len() >= 32) {
        let parts: Vec<&str> = word.split('-').collect();
        for p in parts.iter().filter(|p| !nil(p)) {
            if hex(p, 32) {
                out.insert(p.to_ascii_lowercase());
            } else if hex(p, 64) {
                out.insert(format!("sha256:{}", p.to_ascii_lowercase()));
            }
        }
        let uuids = parts.windows(5).map(|w| w.join("-")).filter(|u| is_uuid(u) && !nil(u));
        out.extend(uuids.map(|u| u.to_ascii_lowercase()));
    }
}

/// Whether the whole text is one identity, written as the project writes it.
pub fn is_identity(s: &str) -> bool {
    let mut found = BTreeSet::new();
    in_text(s, &mut found);
    found.len() == 1 && found.contains(s)
}

/// Every identity anywhere in `v`: whole strings, parts of strings and object keys.
pub fn identities(v: &CValue, out: &mut BTreeSet<String>) {
    match v {
        CValue::Str(s) => in_text(s, out),
        CValue::Arr(xs) => xs.iter().for_each(|x| identities(x, out)),
        CValue::Obj(m) => m.iter().for_each(|(k, x)| {
            in_text(k, out);
            identities(x, out);
        }),
        _ => {}
    }
}

/// The identities of an expression's source, which are in its string literals.
pub fn identities_in_source(src: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    in_text(src, &mut out);
    out
}

/// The identities of `v` that no link can replace: object keys and parts of strings.
pub fn fixed_identities(v: &CValue, out: &mut BTreeSet<String>) {
    match v {
        CValue::Str(s) if is_identity(s) => {}
        CValue::Str(s) => in_text(s, out),
        CValue::Arr(xs) => xs.iter().for_each(|x| fixed_identities(x, out)),
        CValue::Obj(m) => m.iter().for_each(|(k, x)| {
            in_text(k, out);
            fixed_identities(x, out);
        }),
        _ => {}
    }
}

/// Every whole text in `v`, keys left out.
pub fn texts(v: &CValue, out: &mut BTreeSet<String>) {
    match v {
        CValue::Str(s) => drop(out.insert(s.clone())),
        CValue::Arr(xs) => xs.iter().for_each(|x| texts(x, out)),
        CValue::Obj(m) => m.values().for_each(|x| texts(x, out)),
        _ => {}
    }
}

// ------------------------------------------------------------------ places in events

/// The first place of every whole-string identity in `events`, a list of `{"body", "type"}`.
pub fn places(events: &[CValue], step: Uuid7) -> BTreeMap<String, Link> {
    struct Walk<'a> {
        step: Uuid7,
        event: &'a str,
        path: String,
        counts: Vec<usize>,
        out: BTreeMap<String, Link>,
    }
    fn walk(v: &CValue, w: &mut Walk<'_>) {
        let length = w.path.len();
        match v {
            CValue::Str(s) if is_identity(s) && !w.out.contains_key(s) => {
                let (event, path) = (w.event.to_owned(), w.path.clone());
                w.out.insert(s.clone(), Link { step: w.step, event, path, counts: w.counts.clone() });
            }
            CValue::Arr(xs) => {
                w.counts.push(xs.len());
                for (i, x) in xs.iter().enumerate() {
                    w.path.push_str(&format!("/{i}"));
                    walk(x, w);
                    w.path.truncate(length);
                }
                w.counts.pop();
            }
            CValue::Obj(m) => {
                for (k, x) in m {
                    w.path.push('/');
                    w.path.push_str(&k.replace('~', "~0").replace('/', "~1"));
                    walk(x, w);
                    w.path.truncate(length);
                }
            }
            _ => {}
        }
    }
    let mut out = BTreeMap::new();
    for (i, e) in events.iter().enumerate() {
        let CValue::Obj(o) = e else { continue };
        let (Some(CValue::Str(event)), Some(body)) = (o.get("type"), o.get("body")) else { continue };
        let mut w = Walk { step, event, path: format!("/{i}/body"), counts: vec![events.len()], out };
        walk(body, &mut w);
        out = w.out;
    }
    out
}

impl Link {
    /// The identity at this place of another entry's events; `None` when they have another shape.
    pub fn read<'a>(&self, events: &'a [CValue]) -> Option<&'a str> {
        let mut counts = self.counts.iter();
        if counts.next() != Some(&events.len()) {
            return None;
        }
        let mut keys = self.path.strip_prefix('/')?.split('/');
        let CValue::Obj(event) = events.get(keys.next()?.parse::<usize>().ok()?)? else { return None };
        if !matches!(event.get("type"), Some(CValue::Str(t)) if *t == self.event) || keys.next() != Some("body") {
            return None;
        }
        let mut at = event.get("body")?;
        for k in keys {
            at = match at {
                CValue::Obj(o) => o.get(&k.replace("~1", "/").replace("~0", "~"))?,
                CValue::Arr(xs) if counts.next() == Some(&xs.len()) => xs.get(k.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        match at {
            CValue::Str(s) if counts.next().is_none() && is_identity(s) => Some(s),
            _ => None,
        }
    }
}

// ------------------------------------------------------------------ the document

impl Elements {
    /// Reads a program's `meta` strictly; `Err` says which key is malformed.
    pub fn read(meta: &Opaque) -> Result<Elements, &'static str> {
        const LINKS: &str = "meta.recorded_elements is malformed";
        const SHARED: &str = "meta.shared_elements is malformed";
        let mut out = Elements { stage: RecordedStage::read(meta)?, ..Elements::default() };
        match meta.get(RECORDED_ELEMENTS) {
            None => {}
            Some(CValue::Obj(m)) if m.len() <= MAX_LINKS => {
                for (id, v) in m {
                    let link = read_link(v).filter(|_| is_identity(id)).ok_or(LINKS)?;
                    out.linked.insert(id.clone(), link);
                }
            }
            Some(_) => return Err(LINKS),
        }
        const FILES: &str = "meta.recorded_files is malformed";
        match meta.get(RECORDED_FILES) {
            None => {}
            Some(CValue::Obj(m)) if m.len() <= MAX_LINKS => {
                for (read, v) in m {
                    let text = |k: &str| match v {
                        CValue::Obj(o) if o.len() == 3 => match o.get(k) {
                            Some(CValue::Str(s)) => Ok(s.clone()),
                            _ => Err(FILES),
                        },
                        _ => Err(FILES),
                    };
                    let step = Uuid7::parse(&text("step")?).ok_or(FILES)?;
                    let link = FileLink { step, param: text("param")?, target: text("target")? };
                    out.files.insert(read.clone(), link);
                }
            }
            Some(_) => return Err(FILES),
        }
        match meta.get(SHARED_ELEMENTS) {
            None => {}
            Some(CValue::Arr(xs)) if xs.len() <= MAX_LINKS => {
                for x in xs {
                    let CValue::Str(s) = x else { return Err(SHARED) };
                    if s.is_empty() || s.len() > MAX_SHARED_BYTES || !out.shared.insert(s.clone()) {
                        return Err(SHARED);
                    }
                }
            }
            Some(_) => return Err(SHARED),
        }
        if out.linked.keys().any(|id| out.shared.contains(id)) {
            return Err(SHARED);
        }
        const PINS: &str = "meta.shared_files is malformed";
        match meta.get(SHARED_FILES) {
            None => {}
            Some(CValue::Obj(m)) if m.len() <= MAX_LINKS => {
                for (file, v) in m {
                    let digest = if let CValue::Str(d) = v { Digest::parse(d).ok() } else { None };
                    let digest = digest.filter(|_| out.shared.contains(file)).ok_or(PINS)?;
                    out.pins.insert(file.clone(), digest);
                }
            }
            Some(_) => return Err(PINS),
        }
        Ok(out)
    }

    /// Writes the keys into `meta`; an empty one is left out.
    pub fn write(&self, meta: &mut Opaque) {
        let text = |s: &str| CValue::Str(s.to_owned());
        let link = |l: &Link| {
            super::call::obj([
                ("counts", CValue::Arr(l.counts.iter().map(|n| CValue::Num(*n as f64)).collect())),
                ("event", text(&l.event)),
                ("path", text(&l.path)),
                ("step", text(&l.step.to_string())),
            ])
        };
        match &self.stage {
            Some(s) => drop(meta.insert(RECORDED_STAGE.to_owned(), s.to_value())),
            None => drop(meta.remove(RECORDED_STAGE)),
        }
        let linked = CValue::Obj(self.linked.iter().map(|(id, l)| (id.clone(), link(l))).collect());
        let shared = CValue::Arr(self.shared.iter().map(|s| text(s)).collect());
        let file = |l: &FileLink| {
            super::call::obj([
                ("param", text(&l.param)),
                ("step", text(&l.step.to_string())),
                ("target", text(&l.target)),
            ])
        };
        let files = CValue::Obj(self.files.iter().map(|(read, l)| (read.clone(), file(l))).collect());
        let pins = CValue::Obj(self.pins.iter().map(|(file, d)| (file.clone(), text(d.as_str()))).collect());
        for (key, value, empty) in [
            (RECORDED_ELEMENTS, linked, self.linked.is_empty()),
            (RECORDED_FILES, files, self.files.is_empty()),
            (SHARED_ELEMENTS, shared, self.shared.is_empty()),
            (SHARED_FILES, pins, self.pins.is_empty()),
        ] {
            if empty {
                meta.remove(key);
            } else {
                meta.insert(key.to_owned(), value);
            }
        }
    }

    /// The links by the step that makes them.
    pub fn by_step(&self) -> BTreeMap<Uuid7, Vec<(String, Link)>> {
        let mut out: BTreeMap<Uuid7, Vec<(String, Link)>> = BTreeMap::new();
        for (id, l) in &self.linked {
            out.entry(l.step).or_default().push((id.clone(), l.clone()));
        }
        out
    }

    /// `v` with every linked identity replaced by the one in `now`. `Err` names a linked identity
    /// whose step has not run: the recorded one is never sent.
    pub fn relink(&self, v: &CValue, now: &BTreeMap<String, String>) -> Result<CValue, String> {
        Ok(match v {
            CValue::Str(s) if self.linked.contains_key(s) => CValue::Str(now.get(s).ok_or_else(|| s.clone())?.clone()),
            CValue::Arr(xs) => CValue::Arr(xs.iter().map(|x| self.relink(x, now)).collect::<Result<_, _>>()?),
            CValue::Obj(m) => CValue::Obj(
                m.iter().map(|(k, x)| Ok((k.clone(), self.relink(x, now)?))).collect::<Result<_, String>>()?,
            ),
            other => other.clone(),
        })
    }
}

fn read_link(v: &CValue) -> Option<Link> {
    let CValue::Obj(l) = v else { return None };
    let (4, Some(CValue::Arr(counts)), Some(CValue::Str(event)), Some(CValue::Str(path)), Some(CValue::Str(step))) =
        (l.len(), l.get("counts"), l.get("event"), l.get("path"), l.get("step"))
    else {
        return None;
    };
    let count = |c: &CValue| match c {
        CValue::Num(n) if n.fract() == 0.0 && (1.0..=9e15).contains(n) => Some(*n as usize),
        _ => None,
    };
    let counts = counts.iter().map(count).collect::<Option<_>>()?;
    let link = Link { step: Uuid7::parse(step)?, event: event.clone(), path: path.clone(), counts };
    path.starts_with('/').then_some(link)
}
