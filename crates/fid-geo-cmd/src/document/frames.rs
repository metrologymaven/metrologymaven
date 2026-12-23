//! One name for one coordinate system, whichever command made it.
//!
//! `geo.create_frame@1` and `align.create_frame@1` both make a frame with a name, and for a person that is one
//! kind of thing. The frames of the alignments have a model of their own, with alignments above them that are run
//! again, get another parent or are deleted. So they are not in the [`FrameTree`] of the geometry, whose digest is
//! part of the results in old journals, and nothing here keeps a copy of them: a command asks the host what they
//! are now ([`GeometryHost::aligned`]).
//!
//! - A new frame gets no name that the other kind has.
//! - `geo.resolve_transform@1` finds every frame, and says which alignment one hangs on.
//! - `geo.apply_transform@1` takes a frame that hangs on no alignment. The others move with their alignment, and
//!   an element that was placed there would not. The event says how large the element is there.
//! - The other commands change frames of the geometry only, and say so.
//!
//! An ID always means the frame that has it. An old project can have a name in both kinds; then the name is
//! refused with both IDs. In a replay of the journal a name still means what it meant: the frame of the geometry.
//!
//! [`GeometryHost::aligned`]: crate::geometry::bus::GeometryHost::aligned

use super::{broken, fields, refusal, FrameId, Transform, Uuid};
use super::{APPLY_TRANSFORM, CREATE_FRAME, DELETE_FRAME, RESOLVE_TRANSFORM, SET_TRANSFORM};
use crate::frame_cmds::{self, frame_uuid};
use crate::geometry::bus::GeometryState;
use crate::GeoCmdError;
use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_geo_frame::{Frame, FrameKind, FrameTree};
use std::collections::BTreeMap;

/// A frame that `align.create_frame@1` made.
pub struct Aligned {
    pub id: Uuid,
    pub name: String,
    /// The alignment that it hangs on, itself or through the frames above it.
    pub on: Option<Uuid>,
    /// Where it is now, in the world, and the codes of what is doubtful about that; or why it must not be used.
    pub place: Result<(Transform, Vec<&'static str>), BusError>,
}

/// Asks the host for the frames of the alignments.
pub(super) type Ask<'a> = dyn Fn() -> Result<Vec<Aligned>, BusError> + 'a;

/// Whether two names are the same to a person: capitals make no difference.
pub fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Whether a new frame can have the name. One that reads as an ID could stand for another frame.
pub fn is_a_name(name: &str) -> bool {
    !name.is_empty()
        && !name.eq_ignore_ascii_case("world")
        && fid_project::ElementName::new(name).is_ok()
        && Uuid::parse(name).is_err()
        && FrameId::parse(name).is_err()
}

fn frame_id(id: &Uuid) -> FrameId {
    FrameId::from_bytes(*id.as_bytes())
}

/// How many metres one unit is in a frame that has or can have elements.
pub(super) fn metres(state: &GeometryState, id: &Uuid) -> Result<f64, GeoCmdError> {
    match state.aligned.get(id) {
        Some(metres) if state.frames.get(frame_id(id)).is_none() => Ok(*metres),
        _ => frame_cmds::metres_per_unit(&state.frames, frame_id(id)),
    }
}

/// Folds that an element is in the frame `to`. The event has `metres` exactly when the geometry does not know it.
pub(super) fn placed_in(state: &mut GeometryState, to: Uuid, metres: Option<&CValue>) -> Result<(), BusError> {
    let known = state.frames.get(frame_id(&to)).is_some();
    let metres = match metres {
        None if known => return Ok(()),
        Some(CValue::F64Bits(x)) if !known => *x,
        Some(CValue::Str(s)) if !known => s
            .strip_prefix("0x")
            .filter(|digits| digits.len() == 16)
            .and_then(|digits| u64::from_str_radix(digits, 16).ok())
            .map(f64::from_bits)
            .ok_or_else(|| broken("the size of a unit is not a number"))?,
        _ => return Err(broken(format!("an element in the unknown frame {to}"))),
    };
    if !(metres.is_finite() && metres > 0.0) {
        return Err(broken("the size of a unit is not above zero"));
    }
    state.aligned.insert(to, metres);
    Ok(())
}

/// What the lookup of the frames in a call gives.
pub(super) struct Found {
    /// The parameters, with the ID in place of the name of a frame of the alignments.
    pub params: BTreeMap<String, CValue>,
    /// The frames that the command works in: those of the geometry, and those of the alignments that it names.
    pub frames: FrameTree,
    /// What is doubtful about them.
    warnings: Vec<&'static str>,
    /// The frames that move with an alignment, each with that alignment.
    moving: BTreeMap<Uuid, Uuid>,
}

impl Found {
    /// Adds to the answer of a command that reads what the place of a frame rests on.
    pub fn tell(&self, answer: &mut CValue) {
        let CValue::Obj(o) = answer else { return };
        let text = |s: String| CValue::Str(s);
        if !self.warnings.is_empty() {
            let codes = self.warnings.iter().map(|w| text((*w).to_string())).collect();
            o.insert("warnings".to_string(), CValue::Arr(codes));
        }
        if !self.moving.is_empty() {
            let row = |(frame, on): (&Uuid, &Uuid)| {
                let row = [("alignment", on), ("frame", frame)];
                CValue::Obj(row.map(|(k, id)| (k.to_string(), text(id.to_string()))).into())
            };
            o.insert("moves_with".to_string(), CValue::Arr(self.moving.iter().map(row).collect()));
        }
    }

    /// How many metres one unit is in the frame `id` of the alignments; none for one of the geometry.
    pub fn metres_of(&self, state: &GeometryState, id: &Uuid) -> Option<f64> {
        if state.frames.get(frame_id(id)).is_some() {
            return None;
        }
        frame_cmds::metres_per_unit(&self.frames, frame_id(id)).ok()
    }

    /// Puts a frame of the alignments among the frames, under its ID, because an old project can have its name twice.
    fn add(&mut self, id: &Uuid, place: Transform) -> Result<(), BusError> {
        if self.frames.get(frame_id(id)).is_some() {
            return Ok(());
        }
        let frame = Frame {
            id: frame_id(id),
            // No frame can be given such a name (`is_a_name`).
            name: id.to_string(),
            kind: FrameKind::User,
            parent: Some(FrameId::WORLD),
            to_parent: place,
        };
        self.frames.insert(frame).map_err(|_| broken("a frame of an alignment does not fit into the frames"))
    }
}

/// The ID that a text is.
fn read_id(text: &str) -> Option<Uuid> {
    let id = Uuid::parse(text).ok();
    id.or_else(|| FrameId::parse(text).ok().map(|id| Uuid::from_bytes(id.to_bytes())))
}

/// The frame of the alignments that `text` names; none for one of the geometry, the world, or nothing, which the
/// command itself looks up.
fn named<'f>(
    state: &GeometryState,
    text: &str,
    replays: bool,
    aligned: &'f Result<Vec<Aligned>, BusError>,
) -> Result<Option<&'f Aligned>, BusError> {
    if text.eq_ignore_ascii_case("world") {
        return Ok(None);
    }
    let own = state.frames.find_by_name(text).map(frame_uuid);
    let id = read_id(text).filter(|_| !(replays && own.is_some()));
    if id.is_some_and(|id| state.frames.get(frame_id(&id)).is_some()) {
        return Ok(None);
    }
    let all = match (aligned, own) {
        (Ok(all), _) => all,
        (_, Some(_)) if replays => return Ok(None),
        // The alignments of the project cannot be read, so nobody knows whether one of their frames has the name too.
        // An ID was found above.
        (Err(why), _) => return Err(why.clone()),
    };
    if let Some(one) = id.and_then(|id| all.iter().find(|f| f.id == id)) {
        return Ok(Some(one));
    }
    let mut called = all.iter().filter(|f| f.name.eq_ignore_ascii_case(text));
    match (called.next(), own) {
        (_, Some(_)) if replays => Ok(None),
        (Some(one), Some(own)) => Err(refusal(&GeoCmdError::AmbiguousFrame(vec![own, one.id]))),
        (one, _) => Ok(one),
    }
}

/// Looks up the frames that `params` of a frame command name, and refuses what the command cannot do with them.
pub(super) fn found(
    state: &GeometryState,
    command: &str,
    params: &CValue,
    replays: bool,
    ask: &Ask<'_>,
) -> Result<Found, BusError> {
    let o = fields(params)?.clone();
    let mut found = Found { params: o, frames: state.frames.clone(), warnings: Vec::new(), moving: BTreeMap::new() };
    let (keys, takes): (&[&str], bool) = match command {
        RESOLVE_TRANSFORM => (&["from", "to"], true),
        APPLY_TRANSFORM => (&["to"], true),
        CREATE_FRAME => (&["parent"], false),
        SET_TRANSFORM => (&["frame", "parent"], false),
        DELETE_FRAME => (&["frame"], false),
        _ => return Ok(found),
    };
    // Where the element is that is to be moved.
    let from = match found.params.get("element") {
        Some(CValue::Str(id)) if command == APPLY_TRANSFORM => {
            let at = Uuid::parse(id).ok().and_then(|id| state.placed.get(&id));
            at.map(|at| Uuid::from_bytes(at.to_bytes())).filter(|at| state.frames.get(frame_id(at)).is_none())
        }
        _ => None,
    };
    // In a replay the call was good, and what the geometry has is what it meant.
    let settled = |key: &&str| match found.params.get(*key) {
        Some(CValue::Str(s)) => s.eq_ignore_ascii_case("world") || state.frames.find_by_name(s).is_some(),
        _ => true,
    };
    let aligned = if replays && from.is_none() && keys.iter().all(settled) { Ok(Vec::new()) } else { ask() };
    if command == CREATE_FRAME && !replays {
        if let Some(CValue::Str(name)) = found.params.get("name") {
            // Nobody may take the name of the world, and the command says so itself.
            let own = state.frames.frames().map(|f| f.name.as_str()).filter(|own| *own != "world");
            let others = aligned.as_ref().map_err(Clone::clone)?.iter().map(|f| f.name.as_str());
            if own.chain(others).any(|other| same(name, other)) {
                return Err(refusal(&GeoCmdError::BadParams("duplicate frame name")));
            }
        }
    }
    for key in keys {
        let Some(CValue::Str(text)) = found.params.get(*key) else { continue };
        let Some(frame) = named(state, text, replays, &aligned)? else { continue };
        let why = |what: String| refusal(&GeoCmdError::FrameOfAlignment { frame: frame.id, what });
        if !takes {
            let what = if *key == "parent" {
                "a frame of geo.create_frame stands in the world or in another one of these. Give align.create_frame \
                 the parent instead"
            } else {
                "the commands geo.set_transform and geo.delete_frame are for the frames of geo.create_frame"
            };
            return Err(why(what.to_string()));
        }
        let (at, warnings) = frame.place.clone()?;
        if let Some(on) = frame.on {
            if command == APPLY_TRANSFORM {
                return Err(why(format!(
                    "it hangs on the alignment {on} and moves with it, and an element that is placed in it would not. A \
                     frame that stays where that alignment is now: fid align create-frame --name <name> --mode \
                     from_alignment --source {on}. In that one, a frame with the same --translate and --rotation as \
                     this one, and --parent-frame, stands where this one is now"
                )));
            }
            found.moving.insert(frame.id, on);
        }
        found.add(&frame.id, at)?;
        found.warnings.extend(warnings);
        found.params.insert((*key).to_string(), CValue::Str(frame.id.to_string()));
    }
    if let Some(from) = from {
        let all = aligned.as_ref().map_err(Clone::clone)?;
        let frame = all.iter().find(|f| f.id == from).ok_or_else(|| broken("an element in a frame that is gone"))?;
        let (at, warnings) = frame.place.clone()?;
        found.add(&from, at)?;
        found.warnings.extend(warnings);
    }
    found.warnings.sort_unstable();
    found.warnings.dedup();
    Ok(found)
}
