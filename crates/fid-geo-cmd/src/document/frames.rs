//! One name for one coordinate system, whichever command made it.
//!
//! `geo.create_frame@1` and `align.create_frame@1` both make a frame with a name, and for a person that is one
//! kind of thing. The frames of the alignments have a model of their own, so they are not in the
//! [`FrameTree`] of the geometry: its digest is part of the results in old journals. The project tells of them
//! with [`note`], and the commands here find them beside the tree.
//!
//! - A new frame gets no name that the other kind has.
//! - `geo.resolve_transform@1` finds every frame. The place of one that hangs on an alignment is what that
//!   alignment says now, which the host knows ([`GeometryHost::aligned_pose`]).
//! - `geo.apply_transform@1` takes a frame that hangs on no alignment. The others move with their alignment, and
//!   an element that was placed there would not.
//! - The other commands change frames of the geometry only, and say so.
//!
//! An old project can have a name in both kinds. Then the name is refused with both IDs. In a replay of the
//! journal it still means what it meant: the frame of the geometry.
//!
//! [`GeometryHost::aligned_pose`]: crate::geometry::bus::GeometryHost::aligned_pose

use super::{fields, FrameId, FrameTree, Transform, Uuid};
use super::{APPLY_TRANSFORM, CREATE_FRAME, DELETE_FRAME, RESOLVE_TRANSFORM, SET_TRANSFORM};
use crate::frame_cmds::frame_uuid;
use crate::geometry::bus::GeometryState;
use crate::GeoCmdError;
use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_geo_frame::{Frame, FrameKind};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// What a frame of the alignments stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parent {
    World,
    Frame(Uuid),
    Alignment(Uuid),
}

/// A frame that `align.create_frame@1` made.
#[derive(Debug, Clone, PartialEq)]
pub struct Aligned {
    pub name: String,
    pub parent: Parent,
    pub to_parent: Transform,
}

/// Where a frame is now, in the world, and the codes of what is doubtful about that.
pub struct Now {
    pub at: Transform,
    pub warnings: Vec<String>,
}

/// Records a frame of the alignments. The project calls it for their events, in the order of the commits.
pub fn note(state: &mut GeometryState, id: Uuid, frame: Aligned) {
    state.aligned.insert(id, frame);
}

/// The alignment that the frame `id` hangs on, itself or through the frames above it.
fn behind(state: &GeometryState, id: &Uuid) -> Option<Uuid> {
    let mut at = *id;
    // A parent is made before its child, so the way up ends; the bound is for a broken record.
    for _ in 0..=state.aligned.len() {
        match state.aligned.get(&at)?.parent {
            Parent::World => return None,
            Parent::Frame(up) => at = up,
            Parent::Alignment(on) => return Some(on),
        }
    }
    None
}

/// Whether an element can be in the frame `id`: one of the geometry, or one that no alignment moves.
pub(super) fn holds(state: &GeometryState, id: &Uuid) -> bool {
    state.frames.get(FrameId::from_bytes(*id.as_bytes())).is_some()
        || (state.aligned.contains_key(id) && behind(state, id).is_none())
}

/// The frames of the geometry with those of the alignments that nothing moves. These have their ID as their
/// name here, because an old project can have the name twice.
pub(super) fn all(state: &GeometryState) -> Cow<'_, FrameTree> {
    if state.aligned.is_empty() {
        return Cow::Borrowed(&state.frames);
    }
    let mut tree = state.frames.clone();
    let mut open: Vec<(&Uuid, &Aligned)> = state.aligned.iter().filter(|(id, _)| behind(state, id).is_none()).collect();
    // Parents first, whatever the order of the IDs.
    while !open.is_empty() {
        let before = open.len();
        open.retain(|(id, frame)| {
            let parent = match frame.parent {
                Parent::Frame(up) => FrameId::from_bytes(*up.as_bytes()),
                _ => FrameId::WORLD,
            };
            tree.get(parent).is_none() || !put(&mut tree, id, parent, frame.to_parent)
        });
        if open.len() == before {
            break;
        }
    }
    Cow::Owned(tree)
}

fn put(tree: &mut FrameTree, id: &Uuid, parent: FrameId, to_parent: Transform) -> bool {
    let frame = Frame {
        id: FrameId::from_bytes(*id.as_bytes()),
        name: format!("frame:{id}"),
        kind: FrameKind::User,
        parent: Some(parent),
        to_parent,
    };
    tree.insert(frame).is_ok()
}

/// What a text that names a frame means.
enum Named {
    /// One of the geometry, the world, or nothing: for the command itself.
    Own,
    Aligned(Uuid),
}

fn named(state: &GeometryState, text: &str, replays: bool) -> Result<Named, GeoCmdError> {
    if text.eq_ignore_ascii_case("world") {
        return Ok(Named::Own);
    }
    let own = state.frames.find_by_name(text).map(frame_uuid);
    if own.is_some() && replays {
        return Ok(Named::Own);
    }
    let mut ids: Vec<Uuid> = own.into_iter().collect();
    ids.extend(state.aligned.iter().filter(|(_, f)| f.name.eq_ignore_ascii_case(text)).map(|(id, _)| *id));
    match (ids.as_slice(), own) {
        ([_], Some(_)) => Ok(Named::Own),
        ([one], None) => Ok(Named::Aligned(*one)),
        ([], _) => {
            let id = Uuid::parse(text).ok().filter(|id| state.aligned.contains_key(id));
            Ok(id.map_or(Named::Own, Named::Aligned))
        }
        _ => Err(GeoCmdError::AmbiguousFrame(ids)),
    }
}

/// Where a frame that hangs on an alignment is now.
pub(super) type Pose<'a> = dyn Fn(&Uuid) -> Result<Now, BusError> + 'a;

/// What the lookup of the frames in a call gives.
pub(super) struct Found<'s> {
    /// The parameters, with the ID in place of the name of a frame of the alignments.
    pub params: BTreeMap<String, CValue>,
    /// The frames that the command works in.
    pub frames: Cow<'s, FrameTree>,
    /// What is doubtful about them.
    pub warnings: Vec<String>,
    /// The frames that move with an alignment, each with that alignment.
    pub moving: BTreeMap<Uuid, Uuid>,
}

impl Found<'_> {
    /// Adds to the answer of a command that reads what the place of a frame rests on.
    pub fn tell(&self, answer: &mut CValue) {
        let CValue::Obj(o) = answer else { return };
        let text = |s: String| CValue::Str(s);
        if !self.warnings.is_empty() {
            o.insert("warnings".to_string(), CValue::Arr(self.warnings.iter().cloned().map(text).collect()));
        }
        if !self.moving.is_empty() {
            let row = |(frame, on): (&Uuid, &Uuid)| {
                let row = [("alignment", on), ("frame", frame)];
                CValue::Obj(row.map(|(k, id)| (k.to_string(), text(id.to_string()))).into())
            };
            o.insert("moves_with".to_string(), CValue::Arr(self.moving.iter().map(row).collect()));
        }
    }
}

/// Looks up the frames that `params` of a frame command name, and refuses what the command cannot do with them.
pub(super) fn found<'s>(
    state: &'s GeometryState,
    command: &str,
    params: &CValue,
    replays: bool,
    pose: &Pose<'_>,
) -> Result<Found<'s>, BusError> {
    let (mut warnings, mut moving) = (Vec::new(), BTreeMap::new());
    let mut o = fields(params)?.clone();
    let refusal = |e: GeoCmdError| super::refusal(&e);
    if command == CREATE_FRAME && !replays {
        if let Some(CValue::Str(name)) = o.get("name") {
            let same = |f: &&Aligned| f.name.eq_ignore_ascii_case(name);
            if state.aligned.values().any(|f| same(&f)) {
                return Err(refusal(GeoCmdError::BadParams("duplicate frame name")));
            }
        }
    }
    let (keys, takes): (&[&str], bool) = match command {
        RESOLVE_TRANSFORM => (&["from", "to"], true),
        APPLY_TRANSFORM => (&["to"], true),
        CREATE_FRAME => (&["parent"], false),
        SET_TRANSFORM => (&["frame", "parent"], false),
        DELETE_FRAME => (&["frame"], false),
        _ => (&[], false),
    };
    let mut frames = if takes { all(state) } else { Cow::Borrowed(&state.frames) };
    for key in keys {
        let Some(CValue::Str(text)) = o.get(*key) else { continue };
        let Named::Aligned(id) = named(state, text, replays).map_err(refusal)? else { continue };
        let why = |what: String| refusal(GeoCmdError::FrameOfAlignment { frame: id, what });
        if !takes {
            let what = if *key == "parent" {
                "a frame of geo.create_frame stands in the world or in another one of these. Give align.create_frame \
                 the parent instead"
            } else {
                "the commands geo.set_transform and geo.delete_frame are for the frames of geo.create_frame"
            };
            return Err(why(what.to_string()));
        }
        if let Some(on) = behind(state, &id) {
            if command == APPLY_TRANSFORM {
                return Err(why(format!(
                    "it hangs on the alignment {on} and moves with it, and an element that is placed in it would not. A \
                     frame that stays where that alignment is now: fid align create-frame --name <name> --mode \
                     from_alignment --source {on}. In that one, a frame with the same --translate and --rotation as \
                     this one, and --parent-frame, stands where this one is now"
                )));
            }
            let now = pose(&id)?;
            warnings.extend(now.warnings);
            moving.insert(id, on);
            let tree = frames.to_mut();
            let fid = FrameId::from_bytes(*id.as_bytes());
            if tree.get(fid).is_none() && !put(tree, &id, FrameId::WORLD, now.at) {
                return Err(super::broken("a frame of an alignment does not fit into the frames"));
            }
        }
        o.insert((*key).to_string(), CValue::Str(id.to_string()));
    }
    warnings.sort();
    warnings.dedup();
    Ok(Found { params: o, frames, warnings, moving })
}
