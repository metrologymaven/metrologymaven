//! `VIZ.CAPTURE` on the open project's bus: scripted animations and the attachment of the video
//! segments made from them.
//!
//! `capture.render_animation@1` shows either the project's geometry or one deviation field. For a
//! field every colour comes from the committed field, the committed colour map and the kernel's
//! own band result for the two; nothing is coloured by hand. Images are illustrations bound to
//! those digests by the manifest, never values of record (C2).
pub(crate) mod best;
mod export;
mod framing;
mod label_set;
mod labels;
mod maps;
mod placed;
pub(crate) mod report;
pub(crate) mod session;
mod shape;
mod still;
use crate::{
    inspection::align::Poses,
    scan::{Host, Snapshot},
    sources::ProjectParts,
    views::{self, interactive::Interactive},
};
use fid_bus::{
    error::{BusError, Detail, InternalReason, PolicyReason, PreconditionReason, ValidationReason},
    handler::{
        EntityId, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView,
        ValidParams,
    },
};
use fid_bus_api::{ApiReply, BusCall};
use fid_canon::CValue as V;
use fid_capture::{
    anim::{self, AnimError, Axis, Frame},
    rec::policy::{Decision, ForbidCause, MediaKind, Permission, Policy, Recording, RecordingPolicy},
    shot::{self, Background, Format, ShotError},
    track::sample,
    verify::{verify_recording, VerifyError},
};
use fid_capture_video::{
    encode::{EncodeParams, Preset, SegmentEncoder, TimedFrame},
    pipe::{Finished, FrameMeta, SegmentWriter, Source, FORMAT as SEGMENT_FORMAT},
};
use fid_geo_cmd::scan_def::{obj, text};
use fid_geo_frame::Transform;
use fid_geo_ooc::ChunkStore;
use fid_overlay::{
    cmap::{
        hollow::{self, HOLLOWS},
        metal::{self, Metal},
        shade::{shade_field, Limits, Shade, Shading, MAP_BACKGROUND},
        side::{self, Below, Unmarked},
        spec::{self, Catalogue, Mode, Resolution},
    },
    label::{
        draw::{mark, project, written},
        model::{LabelSet, ViewKey},
    },
    legend::{self, Facts, Legend, NotePanel, Pen, Unjudged},
};
use fid_pick::Target;
use fid_project::{uuid_v7, Uuid};
use fid_project_cmd::SharedSource;
use fid_render::{
    headless::{HeadlessError, Renderer},
    scene::idtab::IdTable,
    shade::{
        back,
        real::{self, Instead, Look, Material},
    },
};
use fid_scan_cmd::Element;
use fid_store::settings::FileStore;
use fid_types::{CommandId, Digest};
use fid_view::{
    draw::{dot, opacity, sub, unit, Mesh, Point, Scene, Sprite, Triangle},
    named::Store,
    nav::{fit_camera, BoundingSphere, StdView},
    state::{default_view_state, LegendLayoutRef, Projection, ViewState},
};
use fid_view_defs::capture::{
    ATTACH_SEGMENT, ATTACH_TRACK, EXPORT_MEDIA, GET_RECORDING_STATUS, RENDER_ANIMATION, START_RECORDING,
    STOP_RECORDING, TAKE_SCREENSHOT, VERIFY_MEDIA,
};
use placed::{Placed, CHANGED, DELETED};
use shape::Shape;
use std::{collections::BTreeMap, sync::Arc};

const DOMAIN: &str = "capture@1";
const OPERATION: &str = "ProjectOperation";
/// Identity of the legend in the scene. It names no project entity.
const LEGEND_ID: Uuid = Uuid::from_u128(0x6c65_6765_6e64_5000_8000_0000_0000_0001);
/// Most fields that one animation shows in turn.
const MAX_PARTS: usize = 8;
/// Largest stored segment or manifest that an attachment reads back.
const MAX_MANIFEST: u64 = 8 << 20;

/// The declared defaults of the four policy keys, for a host that reads no settings file.
pub(crate) fn default_policy() -> RecordingPolicy {
    RecordingPolicy::from_policy(Policy {
        recording: Some(Recording::Allowed),
        window_capture: Some(Permission::Allowed),
        screenshots: Some(Permission::Allowed),
        retention_days: Some(0),
    })
}

fn bad(reason: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(reason))
}
fn missing(reason: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(reason))
}
fn storage(reason: &str) -> BusError {
    BusError::Internal(InternalReason::Storage, Detail::new(reason))
}
impl From<Refusal> for HandlerError {
    fn from(e: Refusal) -> Self {
        e.0.into()
    }
}
#[cfg_attr(test, derive(Debug))]
struct Refusal(BusError);
impl From<AnimError> for Refusal {
    fn from(e: AnimError) -> Self {
        Self(bad(&e.to_string()))
    }
}
impl From<ShotError> for Refusal {
    fn from(e: ShotError) -> Self {
        Self(match e {
            ShotError::Render(HeadlessError::NoAdapter) => missing("NoAdapter"),
            e => bad(&e.to_string()),
        })
    }
}
impl From<legend::Error> for Refusal {
    fn from(e: legend::Error) -> Self {
        if e == legend::Error::Room {
            return Self(bad("the picture is too small for the legend and what it has to say; make it larger"));
        }
        Self(bad(&format!("legend: {e:?}")))
    }
}

fn allowed(policy: &RecordingPolicy, kind: MediaKind) -> Result<(), BusError> {
    match policy.check(kind) {
        Decision::Allow => Ok(()),
        refused => {
            // The policy knows only that it has no value; the reason is with the file.
            let why = match (&refused, FileStore::machine()) {
                (Decision::Forbid { cause: ForbidCause::Unknown, .. }, Err(why)) => format!(" ({why})"),
                _ => String::new(),
            };
            Err(BusError::Policy(
                PolicyReason::ClassForbidden,
                Detail::new(&format!("PolicyForbidden: {refused}{why}")),
            ))
        }
    }
}

struct Args<'a>(&'a BTreeMap<String, V>);
impl<'a> Args<'a> {
    fn of(v: &'a V) -> Result<Self, BusError> {
        if let V::Obj(o) = v {
            Ok(Self(o))
        } else {
            Err(bad("InvalidParams"))
        }
    }
    fn text(&self, key: &str) -> Result<Option<&'a str>, BusError> {
        match self.0.get(key) {
            None => Ok(None),
            Some(V::Str(s)) => Ok(Some(s)),
            Some(_) => Err(bad("InvalidParams")),
        }
    }
    fn flag(&self, key: &str) -> Result<bool, BusError> {
        match self.0.get(key) {
            None => Ok(false),
            Some(V::Bool(b)) => Ok(*b),
            Some(_) => Err(bad("InvalidParams")),
        }
    }
    fn look(&self) -> Result<Look, BusError> {
        match self.text("look")? {
            None | Some("measuring") => Ok(Look::Measuring),
            Some("realistic") => Ok(Look::Realistic),
            Some(_) => Err(bad("InvalidParams")),
        }
    }
    /// Whether the realistic look has a shadow below the part. Where nobody chooses, a part alone has one, and
    /// beside the values of a comparison nothing is added.
    fn contact_shadow(&self, mapped: bool) -> Result<bool, BusError> {
        let chosen = self.0.contains_key("contact_shadow").then(|| self.flag("contact_shadow")).transpose()?;
        match (chosen, self.look()?) {
            (Some(true), Look::Measuring) => Err(bad("contact_shadow needs look realistic")),
            (chosen, look) => Ok(chosen.unwrap_or(look == Look::Realistic && !mapped)),
        }
    }
    /// Whether the realistic look has all colours of the key, and no metal within the middle band.
    fn all_colours(&self, look: Look) -> Result<bool, BusError> {
        match self.flag("all_colours")? {
            true if look == Look::Measuring => Err(bad("all_colours needs look realistic: the other has them always")),
            all => Ok(all),
        }
    }
    fn count(&self, key: &str) -> Result<Option<u32>, BusError> {
        match self.0.get(key) {
            None => Ok(None),
            Some(V::Num(n)) if n.fract() == 0. && (0. ..=4_294_967_295.).contains(n) => Ok(Some(*n as u32)),
            Some(_) => Err(bad("InvalidParams")),
        }
    }
    fn need(&self, key: &str) -> Result<&'a str, BusError> {
        self.text(key)?.ok_or_else(|| bad("InvalidParams"))
    }
    fn size(&self, key: &str) -> Result<u32, BusError> {
        self.count(key)?.ok_or_else(|| bad("InvalidParams"))
    }
}

/// The panel of a picture that has a map but no legend.
struct Notes {
    /// What is doubtful.
    said: Vec<String>,
    facts: Vec<String>,
    pen: Pen,
}
/// What the frames show, and what the manifest says about it.
struct Subject {
    scene: Scene,
    ids: IdTable,
    colormap: Option<Digest>,
    legend: Option<(Legend, Pen)>,
    /// What the picture has to say when it has no legend.
    notes: Option<Notes>,
    /// What of each coloured element is metal in the realistic look, and the words for it.
    metal: BTreeMap<Uuid, Metal>,
    /// What of each coloured element lies below nominal.
    below: BTreeMap<Uuid, Result<Below, Unmarked>>,
    metal_words: Vec<String>,
    about: BTreeMap<String, V>,
    /// Whether it shows a colour map.
    mapped: bool,
    /// Said in the answer of the command and not in the picture.
    hints: Vec<String>,
    /// The comparison that was asked for by name.
    fields: Vec<Uuid>,
    /// What `fit:best` found, where it was asked for.
    corner: Option<best::Corner>,
    /// The labels on what it shows, when they are asked for.
    labels: Option<labels::Labels>,
}

/// Pixels on the left and on the right that the text of any of these takes.
fn reserved(parts: &[Subject], size: [u32; 2]) -> Result<[f64; 2], Refusal> {
    parts.iter().try_fold([0f64; 2], |[left, right], p| {
        let own = p.reserved(size);
        let column = match &p.labels {
            Some(labels) => labels.column(&default_view_state(size[0], size[1]), own)?,
            None => 0.,
        };
        Ok([left.max(own + column), right.max(column)])
    })
}

impl Subject {
    /// Every point that is drawn, without the text.
    fn points(&self) -> Vec<Point> {
        let corners = self.scene.meshes.iter().flat_map(|m| m.vertices.iter().map(|v| v.position));
        corners.chain(self.scene.points.iter().flat_map(|(_, p)| p.iter().map(|s| s.position))).collect()
    }

    /// Says it when a few points far from all the others decide how small everything is.
    fn look_for_strays(&mut self) {
        if framing::strays(&self.points()) {
            self.hint("a few points far from all others make the rest small in the picture");
        }
    }

    fn hint(&mut self, what: &str) {
        self.hints.push(what.to_owned());
        self.about.insert("hints".into(), V::Arr(self.hints.iter().map(|h| text(h)).collect()));
    }

    /// Says it when the legend or the notes stand on the part in one of these views. A `fit:` view leaves
    /// room for them; a saved view is shown as it was saved. Of a long flight around a large scan only some
    /// frames are looked at, evenly spread.
    fn look_behind_panel(&mut self, views: &[ViewState]) -> Result<(), Refusal> {
        const MOST: usize = 100_000_000;
        let one = self.scene.meshes.iter().map(|m| m.triangles.len()).sum::<usize>()
            + self.scene.points.iter().map(|(_, all)| all.len()).sum::<usize>();
        let every = (views.len().saturating_mul(one) / MOST).max(1);
        if every > 1 {
            let (looked, all) = (views.len().div_ceil(every), views.len());
            let said = format!("checked {looked} of {all} frames");
            self.about.insert("covered_by_text".into(), text(&said));
        }
        for view in views.iter().step_by(every) {
            let Some(panel) = self.panel(view)? else { return Ok(()) };
            let planes = planes(view);
            let covers = |shape: &[Point]| {
                let kept = framing::cut(shape, &planes);
                let at: Vec<_> = kept.iter().filter_map(|p| project(view, *p)).collect();
                !at.is_empty() && framing::meets(panel, &at)
            };
            let mut triangles = self.scene.meshes.iter().flat_map(|m| m.triangles.iter().filter_map(|t| m.triangle(t)));
            let mut points = self.scene.points.iter().flat_map(|(_, all)| all);
            if triangles.any(|t| covers(&t.map(|v| v.position))) || points.any(|p| covers(&[p.position])) {
                let panel = if self.legend.is_some() { "the legend covers" } else { "the notes cover" };
                self.hint(&format!(
                    "{panel} a part of what is shown; a view that begins with fit: leaves room for the text"
                ));
                return Ok(());
            }
        }
        Ok(())
    }

    /// Refuses pictures without anything to see, and names the first of several `views`. Where the legend stands on
    /// all that is shown there is nothing to see either. In a film `first` is the number of the first view.
    /// What is only seen from its edge has no pixel: that is known when the picture is drawn.
    fn has_to_be_seen(
        &self,
        views: &[ViewState],
        first: Option<usize>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), HandlerError> {
        // What was seen in one frame is mostly seen in the next one, so that not all is looked at again.
        let mut last = Vec::new();
        for (i, view) in views.iter().enumerate() {
            if cancelled() {
                return Err(HandlerError::Cancelled);
            }
            let Some(why) = self.unseen(view, &mut last)? else { continue };
            let place = first.map_or(String::new(), |first| format!(" in frame {}", first + i));
            return Err(missing(&format!("nothing to show{place}: {why}")).into());
        }
        Ok(())
    }
    fn unseen<'a>(&'a self, view: &ViewState, last: &mut Vec<Part<'a>>) -> Result<Option<&'static str>, Refusal> {
        /// Less than this many pixels across is no picture of a part.
        const LEAST_PX: f64 = 2.;
        // Less than one step of a colour is nothing to see.
        let is_shown = |id| opacity(view, id) > 1. / 255.;
        let meshes = self.scene.meshes.iter().filter(|m| is_shown(m.entity) && !m.triangles.is_empty());
        let points = self.scene.points.iter().filter(|p| is_shown(p.0) && !p.1.is_empty());
        if meshes.clone().next().is_none() && points.clone().next().is_none() {
            return Ok(Some(HIDDEN));
        }
        let planes = planes(view);
        let [w, h] = [view.viewport.width_px, view.viewport.height_px].map(f64::from);
        let panel = self.panel(view)?;
        // The picture without the panel, as areas that may lie over each other.
        let free = match panel {
            None => vec![[0., 0., w, h]],
            Some([l, t, pw, ph]) => {
                let (r, b) = (l + pw, t + ph);
                vec![[0., 0., l, h], [r, 0., w - r, h], [0., 0., w, t], [0., b, w, h - b]]
            }
        };
        let mut seen: Option<[f64; 4]> = None;
        let mut is_covered = false;
        let mut enough = Vec::new();
        // Adds what of a shape can be seen; true when enough was.
        let mut look = |part: Part<'a>| {
            let (shape, room) = match part {
                Part::Triangle(mesh, t) => match mesh.triangle(t) {
                    Some(corners) => (corners.map(|v| v.position).to_vec(), 0.),
                    None => return false,
                },
                // A point is a square in the picture, however far away it is.
                Part::Point(_, p) => (vec![p.position], f64::from(p.size_px) / 2.),
            };
            let cut = framing::cut(&shape, &planes);
            let mut at: Vec<[f64; 2]> = cut.iter().filter_map(|p| project(view, *p)).collect();
            if let (true, Some(&[x, y])) = (room > 0., at.first()) {
                at = vec![[x - room, y - room], [x + room, y - room], [x + room, y + room], [x - room, y + room]];
            }
            let before = seen;
            for [x, y] in free.iter().flat_map(|area| framing::within(*area, &at)) {
                let [a, b, c, d] = seen.unwrap_or([x, y, x, y]);
                seen = Some([a.min(x), b.min(y), c.max(x), d.max(y)]);
            }
            is_covered |= panel.is_some_and(|p| at.len() > 2 && framing::meets(p, &at));
            if seen != before {
                enough.push(part);
            }
            seen.is_some_and(|[a, b, c, d]| (c - a).max(d - b) >= LEAST_PX)
        };
        let again = std::mem::take(last);
        let triangles = meshes.flat_map(|m| m.triangles.iter().map(move |t| Part::Triangle(m, t)));
        let points = points.flat_map(|(id, all)| all.iter().map(move |p| Part::Point(*id, p)));
        let is_seen = again.into_iter().filter(|p| is_shown(p.entity())).chain(triangles).chain(points).any(&mut look);
        if is_seen {
            *last = enough;
            return Ok(None);
        }
        Ok(Some(match (seen, is_covered) {
            (Some(_), _) => SMALL,
            (None, true) => COVERED,
            (None, false) => OUTSIDE,
        }))
    }
    /// The place of the legend or of the notes in the picture.
    fn panel(&self, view: &ViewState) -> Result<Option<[f64; 4]>, Refusal> {
        Ok(match (&self.legend, &self.notes) {
            (Some((legend, pen)), _) => Some(legend::Layout::new(legend, pen, view)?.rect(view)),
            (None, Some(Notes { said, facts, pen })) => Some(NotePanel::new(said, facts, pen, view)?.rect(view)),
            _ => None,
        })
    }

    /// Pixels on the left that the legend or the notes take.
    fn reserved(&self, size: [u32; 2]) -> f64 {
        if self.legend.is_none() && self.notes.is_none() {
            return 0.;
        }
        legend::reserved_px(&default_view_state(size[0], size[1])).min(f64::from(size[0]) / 2.)
    }

    /// Makes the view name the colour map and the legend that this subject is shown with.
    fn bind(&self, view: &mut ViewState) -> Result<(), BusError> {
        view.colormap = self.colormap;
        view.legend = match &self.legend {
            Some((legend, _)) => Some(LegendLayoutRef(legend.digest().map_err(|_| bad("legend"))?)),
            None => view.legend,
        };
        Ok(())
    }

    /// What the picture says to be doubtful, for the answer of the command.
    fn said(&self) -> impl Iterator<Item = &String> {
        let drawn: &[String] = match (&self.legend, &self.notes) {
            (Some((legend, _)), _) => &legend.notes,
            (None, Some(notes)) => &notes.said,
            _ => &[],
        };
        drawn.iter().chain(&self.hints)
    }

    /// Finds the corner if the view is `fit:best`, and gives what the references of the comparisons said. `read` is the
    /// project that this was made from.
    fn find_corner(
        &mut self,
        view: &str,
        read: Option<&Snapshot>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<best::Facing>, HandlerError> {
        if view.strip_prefix("fit:") != Some(best::NAME) {
            return Ok(None);
        }
        if self.mapped && self.fields.is_empty() {
            // It shows each element where it was measured, and the reference is asked where the comparison placed it.
            return Err(bad("fit:best needs field where a comparison is shown: name the comparison").into());
        }
        let facing = match read {
            Some(s) => best::Facing::of(&s.project, &self.fields, &self.scene, cancelled),
            None => Some(best::Facing::default()),
        };
        let facing = facing.ok_or(HandlerError::Cancelled)?;
        self.corner = facing.corner(&self.scene, cancelled).ok_or(HandlerError::Cancelled)?;
        Ok(Some(facing))
    }

    /// The corner that `fit:best` took and how the largest deviations are seen in this view, for the answer and the
    /// manifest. What is not seen is said, and so is a scan that faces inwards.
    fn tell_corner(&mut self, facing: &best::Facing, view: &ViewState) -> Result<Option<V>, Refusal> {
        let Some(from) = self.corner.as_ref().map(|c| c.name) else { return Ok(None) };
        let eye = best::Eye::new(view, &self.scene);
        let sights: Vec<_> = facing.extremes.iter().map(|e| (e, eye.sight(&e.place))).collect();
        let mut told = Vec::new();
        for (extreme, sight) in sights {
            told.push(obj([
                ("deviation_m", V::Num(extreme.deviation_m)),
                ("field", text(&extreme.field.to_string())),
                ("sight", text(sight.as_str())),
            ]));
            let side = if extreme.deviation_m > 0. { "above" } else { "below" };
            match sight {
                best::Sight::Seen => {}
                best::Sight::FarSide => {
                    self.hint(&format!("the largest deviation {side} nominal is on the far side of the part"));
                }
                best::Sight::Hidden => {
                    self.hint(&format!("something stands in front of the largest deviation {side} nominal"));
                }
            }
        }
        if let Some([what, cure]) = facing.reversal() {
            self.remark_if_room(what, std::slice::from_ref(view))?;
            self.hint(&format!("{what}: {cure}"));
        }
        let direction = obj([("from", text(from)), ("places", V::Arr(told))]);
        self.about.insert("direction".into(), direction.clone());
        Ok(Some(direction))
    }

    /// Finds the places of the labels in this view, and says in the picture which are not shown.
    fn place_labels(&mut self, view: &ViewState, key: Option<&ViewKey>) -> Result<(), Refusal> {
        let points = self.points();
        let left = self.reserved([view.viewport.width_px, view.viewport.height_px]);
        let Some(labels) = &mut self.labels else { return Ok(()) };
        let missing = labels.place(view, key, &self.scene, &points, left)?;
        let elsewhere = labels.moved_elsewhere(key);
        self.about.insert("labels".into(), labels.record());
        self.about.insert("label_counts".into(), labels.counts());
        if labels.any_behind() {
            match (&mut self.legend, &mut self.notes) {
                (Some((legend, _)), _) => legend.remarks.push(labels::OPEN_MARK.to_owned()),
                (None, Some(notes)) => notes.facts.push(labels::OPEN_MARK.to_owned()),
                (None, None) => {}
            }
        }
        if elsewhere > 0 {
            self.hint(&format!(
                "{elsewhere} labels were put in place for another camera or size of this view, not for this one"
            ));
        }
        if let Some(why) = missing {
            match (&mut self.legend, &mut self.notes) {
                (Some((legend, _)), _) => legend.notes.push(why),
                (None, Some(notes)) => notes.said.push(why),
                (None, None) => {}
            }
        }
        if let Some((legend, _)) = &self.legend {
            self.about.insert("legend".into(), legend.to_value());
            self.about.insert("legend_digest".into(), text(legend.digest()?.as_str()));
        }
        Ok(())
    }

    /// Puts lines on what is below nominal, on the part and in the key. What the realistic look has as metal is metal by
    /// now and gets none.
    fn mark_below(&mut self) -> Result<(), Refusal> {
        if !self.mapped {
            return Err(Refusal(bad("mark_below_nominal needs a comparison: nothing here is above or below nominal")));
        }
        let maps = std::mem::take(&mut self.below).into_iter().map(|(id, b)| b.map(|b| (id, b)));
        let maps: BTreeMap<_, _> = maps.collect::<Result<_, _>>().map_err(|e| Refusal(missing(&e.to_string())))?;
        side::dress(&mut self.scene, &maps);
        if let Some((legend, _)) = &mut self.legend {
            maps.values().for_each(|b| legend.show_below(b));
            self.about.insert("legend".into(), legend.to_value());
            self.about.insert("legend_digest".into(), text(legend.digest()?.as_str()));
        } else if let Some(notes) = &mut self.notes {
            notes.facts.extend(side::words(maps.values()));
        }
        let said = side::words(maps.values());
        self.about.insert("below_nominal".into(), V::Arr(said.iter().map(|w| text(w)).collect()));
        Ok(())
    }

    /// Makes this ready for the realistic look: metal within the band, or `all` colours, and what the picture
    /// then has to say.
    fn realistic(&mut self, all: bool) -> Result<(), Refusal> {
        let mut said = real::notes(&Material::default(), self.mapped, false);
        if all {
            self.metal.values_mut().for_each(|m| *m = Metal::Nothing);
        }
        metal::dress(&mut self.scene, &self.metal);
        if real::has_hollows(&self.scene, HOLLOWS) {
            // One line says both.
            said.retain(|line| line != real::UNLIT);
            said.push(hollow::WORDS.to_owned());
        }
        match (&mut self.legend, &mut self.notes) {
            (Some((legend, _)), _) => {
                if let Some(metal) = self.metal.values().next() {
                    legend.show_metal(*metal)?;
                }
                legend.remarks.append(&mut said);
                self.about.insert("legend".into(), legend.to_value());
                self.about.insert("legend_digest".into(), text(legend.digest()?.as_str()));
            }
            (None, notes) => {
                if !all {
                    said.splice(0..0, std::mem::take(&mut self.metal_words));
                }
                match notes {
                    Some(notes) => notes.facts.append(&mut said),
                    None => *notes = Some(Notes { said: Vec::new(), facts: said, pen: Pen::new()? }),
                }
            }
        }
        Ok(())
    }

    /// Refuses views that the realistic look cannot draw, and says it when a shadow under the part was asked for
    /// and is in one of them.
    fn realistic_in(&mut self, views: &[ViewState], format: &Format) -> Result<(), Refusal> {
        if let Some(why) = views.iter().find_map(|v| Instead::of(&self.scene, v)) {
            return Err(ShotError::NotRealistic(why).into());
        }
        let alpha = if format.background == Background::Transparent { 0. } else { 1. };
        if !format.contact_shadow || !views.iter().any(|v| real::has_shadow(&self.scene, v, alpha)) {
            return Ok(());
        }
        self.remark(real::SHADOW_WORDS)
    }

    /// Says how the back of a surface is drawn when a comparison shows one in these views. Of a long flight around a
    /// large scan only some frames are looked at, evenly spread, and it is said too when a part has a border.
    fn backs_in(&mut self, views: &[ViewState], cancelled: &dyn Fn() -> bool) -> Result<(), HandlerError> {
        const MOST: usize = 50_000_000;
        if !self.mapped {
            return Ok(());
        }
        let all = &self.scene.meshes;
        let one = all.iter().map(|m| m.triangles.len()).sum::<usize>();
        let every = views.len().saturating_mul(one).div_ceil(MOST).clamp(1, views.len().max(1));
        let mut is_seen = false;
        for view in views.iter().step_by(every) {
            let panel = self.panel(view)?;
            is_seen = back::is_seen(all, view, panel, cancelled).ok_or(HandlerError::Cancelled)?;
            if is_seen {
                break;
            }
        }
        for part in all.iter().filter(|_| every > 1) {
            is_seen = is_seen || back::has_border(part, cancelled).ok_or(HandlerError::Cancelled)?;
        }
        if is_seen {
            self.remark_if_room(back::words(&self.scene.meshes), views)?;
        }
        Ok(())
    }

    /// One more line in the key. A picture that has room for its key without this line is not refused for it.
    fn remark_if_room(&mut self, line: &str, views: &[ViewState]) -> Result<(), Refusal> {
        let fits = |s: &Self| views.first().is_none_or(|v| s.panel(v).is_ok());
        let had_room = fits(self);
        self.remark(line)?;
        if had_room && !fits(self) {
            self.take_back_remark()?;
            self.hint(&format!("no room in the key to say \"{line}\"; a larger picture says it"));
        }
        Ok(())
    }

    fn take_back_remark(&mut self) -> Result<(), Refusal> {
        match (&mut self.legend, &mut self.notes) {
            (Some((legend, _)), _) => {
                legend.remarks.pop();
                self.about.insert("legend".into(), legend.to_value());
                self.about.insert("legend_digest".into(), text(legend.digest()?.as_str()));
            }
            (None, notes) => {
                notes.as_mut().and_then(|n| n.facts.pop());
            }
        }
        Ok(())
    }

    /// One more line in the key, or in the notes of a picture without one.
    fn remark(&mut self, line: &str) -> Result<(), Refusal> {
        match (&mut self.legend, &mut self.notes) {
            (Some((legend, _)), _) => {
                legend.remarks.push(line.to_owned());
                self.about.insert("legend".into(), legend.to_value());
                self.about.insert("legend_digest".into(), text(legend.digest()?.as_str()));
            }
            (None, Some(notes)) => notes.facts.push(line.to_owned()),
            (None, None) => {}
        }
        Ok(())
    }

    /// How many times larger than `size` this has to be rendered, so that no stroke of its text is lost.
    /// The realistic look needs none: it adds up many pictures that are shifted by parts of a pixel.
    fn supersample(&self, view: &ViewState, look: Look) -> Result<u32, Refusal> {
        let px = match (&self.legend, &self.notes) {
            (Some((legend, pen)), _) => legend::Layout::new(legend, pen, view)?.smallest_px(),
            (None, Some(Notes { said, facts, pen })) => NotePanel::new(said, facts, pen, view)?.smallest_px(),
            _ => return Ok(1),
        };
        if look == Look::Realistic {
            return Ok(1);
        }
        let labels = self.labels.as_ref().and_then(labels::Labels::smallest_px);
        Ok(legend::supersample(labels.map_or(px, |l| l.min(px))))
    }

    /// Points have a size in pixels, so in a picture that is made larger and then reduced they have to be as
    /// much larger.
    fn enlarge_points(&mut self, by: u32) {
        let by = u16::try_from(by).unwrap_or(1);
        for sprite in self.scene.points.iter_mut().flat_map(|(_, all)| all) {
            sprite.size_px = sprite.size_px.saturating_mul(by);
        }
    }

    /// Adds the legend or the notes as this view shows them, on top of everything drawn so far.
    fn draw_legend(&mut self, view: &ViewState) -> Result<(), Refusal> {
        if let Some((legend, pen)) = &self.legend {
            let mesh = legend::Layout::new(legend, pen, view)?.draw(pen, view, LEGEND_ID, &mut self.ids)?;
            self.scene.meshes.push(mesh);
        }
        if let Some(Notes { said, facts, pen }) = &self.notes {
            let panel = NotePanel::new(said, facts, pen, view)?;
            let mesh = panel.draw(pen, view, LEGEND_ID, &mut self.ids)?;
            self.scene.meshes.push(mesh);
            let words = |all: &[String]| V::Arr(all.iter().map(|w| text(w)).collect());
            let told = [("facts".to_owned(), words(facts)), ("notes".to_owned(), words(said))];
            self.about.extend(told);
        }
        if let Some(labels) = &self.labels {
            self.scene.meshes.extend(labels.draw(view, &mut self.ids)?);
        }
        Ok(())
    }
}

/// The actual geometry of a deviation field, placed by the alignment of the comparison and drawn by the
/// very function that draws it in the window, from the colours of `fid_overlay::cmap::shade`.
fn field_subject(
    id: Uuid,
    with_legend: bool,
    with_labels: Option<LabelSet>,
    state: &Snapshot,
    placed: Placed,
    cancelled: &dyn Fn() -> bool,
) -> Result<Subject, Refusal> {
    let map = state.color_maps.get(&id).ok_or_else(|| Refusal(missing("unknown_color_map")))?;
    mapped_subject(id, map, with_legend, with_labels, state, placed, cancelled)
}

/// The same in the colours of `map`.
fn mapped_subject(
    id: Uuid,
    map: &spec::ColorMapSpec,
    with_legend: bool,
    with_labels: Option<LabelSet>,
    state: &Snapshot,
    placed: Placed,
    cancelled: &dyn Fn() -> bool,
) -> Result<Subject, Refusal> {
    let refuse = |s: &str| Refusal(missing(s));
    let Some(Element::Field { actual, field }) = state.project.elements.get(&id) else {
        return Err(refuse("unknown_field"));
    };
    let input = map.input();
    if input.mode != Mode::Stepped {
        return Err(refuse("a continuous colour map has no bands to show"));
    }
    let resolution = if input.edges_m.len() == 4 { Resolution::FiveStepCvd } else { Resolution::Native };
    let catalogue = Catalogue::shipped(resolution).map_err(|_| refuse("unknown_palette"))?;
    let bands = spec::to_band_set(map).map_err(|_| refuse("scan.cmp.bad_band_set"))?;
    let binned =
        state.project.compare_surface_bin(id, field.digest(), &bands, None, cancelled).map_err(|e| refuse(e.code()))?;
    // No command gives a comparison its tolerance limits yet.
    let shading = shade_field(map, &catalogue, &binned, field.values(), Limits::default())
        .map_err(|_| refuse("unknown_palette"))?;
    let place = |p: Point| Transform::Rigid(placed.pose).apply_point(&p).map_err(|_| refuse("InvalidGeometry"));
    let shape = Shape::read(&state.project, *actual, place)?;
    let surface = shape.triangles.is_some();
    if shape.points.len() != binned.bins.len() {
        return Err(refuse("geo.selection.stale"));
    }
    let samples = shape.points.iter().zip(field.values()).zip(field.statuses());
    let samples = samples.map(|((&at, &value), &status)| Ok::<_, Refusal>((at, value, status)));
    let samples = legend::samples(samples, shape.triangles.iter().flatten().copied())?;
    let mut legend = Legend::new(map, &binned, &shading, field.digest(), samples, surface)?;
    legend.facts.unjudged = state.unjudged.get(&id).copied();
    let shown = maps::record([actual, &id], field.digest(), map, &shading, &legend.facts, &state.project);
    let (metal, below) = (Metal::of(&shading, surface), Below::of(&shading, surface));
    let metal_words = legend::metal_line(metal, map, &shading)?.into_iter().collect();
    let mut said = placed.notes;
    let mut hints = Vec::new();
    if let Some(sentence) = state.reversed.get(&id) {
        said.insert(0, sentence.to_string());
    }
    if let Some(points) = legend.facts.unjudged {
        said.extend(points.notes(input.display_unit)?);
        hints.extend((points.far > 0).then(|| Unjudged::COMPARE_AGAIN.to_owned()));
    }
    let target = Target::new(shape.element()?, false).map_err(|_| refuse("InvalidGeometry"))?;
    let targets = BTreeMap::from([(*actual, target)]);
    let colours = BTreeMap::from([(*actual, shading.samples)]);
    let (scene, ids) = views::interactive::scene(&targets, &colours).map_err(Refusal)?;

    let mut about = BTreeMap::from([
        ("field".to_owned(), text(&id.to_string())),
        ("field_digest".to_owned(), text(field.digest().as_str())),
        ("colormap_digest".to_owned(), text(map.digest().as_str())),
        ("band_set_digest".to_owned(), text(binned.band_set_digest.as_str())),
        ("alignment".to_owned(), placed.record),
        ("maps".to_owned(), V::Arr(vec![shown.ok_or_else(|| refuse("unknown_color_map"))?])),
    ]);
    let labels = with_labels.map(|set| {
        labels::Labels::of(id, state.project.labels(), set, input.display_unit, &|p| {
            Transform::Rigid(placed.pose).apply_point(&p).ok()
        })
    });
    let labels = labels.transpose()?;
    let mut notes = None;
    let legend = if with_legend {
        legend.notes = said;
        about.insert("legend".into(), legend.to_value());
        about.insert("legend_digest".into(), text(legend.digest()?.as_str()));
        Some((legend, Pen::new()?))
    } else {
        notes = Some(Notes {
            said,
            facts: legend::fact_lines(&[(String::new(), legend.facts, input.display_unit)])?,
            pen: Pen::new()?,
        });
        None
    };
    let mut subject = Subject {
        scene,
        ids,
        colormap: Some(map.digest()),
        legend,
        notes,
        metal: BTreeMap::from([(*actual, metal)]),
        below: BTreeMap::from([(*actual, below)]),
        metal_words,
        about,
        mapped: true,
        hints: Vec::new(),
        fields: vec![id],
        corner: None,
        labels,
    };
    hints.iter().for_each(|h| subject.hint(h));
    Ok(subject)
}

/// The map of a field and what `views::interactive::colour` paints with it.
fn shaded<'a>(
    state: &'a Snapshot,
    id: &Uuid,
    cancelled: &dyn Fn() -> bool,
) -> Result<(&'a spec::ColorMapSpec, Digest, Shading), BusError> {
    let bad = || missing("unknown_color_map");
    let map = state.color_maps.get(id).ok_or_else(bad)?;
    let Some(Element::Field { field, .. }) = state.project.elements.get(id) else { return Err(bad()) };
    let resolution = if map.input().edges_m.len() == 4 { Resolution::FiveStepCvd } else { Resolution::Native };
    let catalogue = Catalogue::shipped(resolution).map_err(|_| bad())?;
    let bands = spec::to_band_set(map).map_err(|_| bad())?;
    let binned = state.project.compare_surface_bin(*id, field.digest(), &bands, None, cancelled);
    let binned = binned.map_err(|e| missing(e.code()))?;
    let shading = shade_field(map, &catalogue, &binned, field.values(), Limits::default()).map_err(|_| bad())?;
    Ok((map, field.digest(), shading))
}

/// What a viewer knows an element by: its name in the project.
fn name_of(id: &Uuid, state: &dyn StateView) -> String {
    let entity = EntityId::new(&id.to_string()).ok().and_then(|id| state.entity(&id));
    match entity.map(|e| e.body) {
        Some(V::Obj(body)) => match body.get("name") {
            Some(V::Str(name)) if !name.trim().is_empty() => name.clone(),
            _ => format!("No name [{}]", mark(id)),
        },
        _ => format!("No name [{}]", mark(id)),
    }
}
/// Names as they are written, each once: those that are alike get the ends of their IDs, or the whole IDs.
fn told_apart(mut names: Vec<(Uuid, String)>) -> Vec<String> {
    for whole in [false, true] {
        let all: Vec<_> = names.iter().map(|(_, n)| n.clone()).collect();
        for (id, name) in names.iter_mut().filter(|(_, n)| all.iter().filter(|a| *a == n).count() > 1) {
            *name = format!("{name} [{}]", if whole { id.to_string() } else { mark(id) });
        }
    }
    names.into_iter().map(|(_, n)| n).collect()
}

/// The notes of all parts, each once.
fn notes_of<'a>(parts: impl IntoIterator<Item = &'a Subject>) -> V {
    let mut all: Vec<&String> = Vec::new();
    for note in parts.into_iter().flat_map(Subject::said) {
        if !all.contains(&note) {
            all.push(note);
        }
    }
    V::Arr(all.into_iter().map(|n| text(n)).collect())
}

/// Something that can be seen in a picture.
#[derive(Clone, Copy)]
enum Part<'a> {
    Triangle(&'a Mesh, &'a Triangle),
    Point(Uuid, &'a Sprite),
}
impl Part<'_> {
    fn entity(&self) -> Uuid {
        match self {
            Self::Triangle(mesh, _) => mesh.entity,
            Self::Point(id, _) => *id,
        }
    }
}

const EDGE: &str =
    "everything is seen from its edge or is finer than a pixel; turn the view or make the picture larger";
const NOTHING: &str = "the project has nothing that a picture can show; import a scan or a part, or make one visible";
const HIDDEN: &str = "the view hides everything; make something visible or use a view that begins with fit:";
const OUTSIDE: &str = "everything is outside of this view or cut away; move the view or use one that begins with fit:";
const SMALL: &str =
    "everything is smaller than two pixels in this view; move closer or use a view that begins with fit:";
const COVERED: &str =
    "the text covers all that is in this view; make the picture larger or use a view that begins with fit:";

/// What a view leaves of a shape: the sides of its clips, what lies before the near plane, and without perspective behind the far one.
fn planes(view: &ViewState) -> Vec<(Point, f64)> {
    let c = &view.camera;
    let ahead = unit(sub(c.target_m, c.eye_m));
    let at = dot(c.eye_m, ahead);
    // The renderer has no far end in perspective.
    let far = matches!(c.projection, Projection::Ortho { .. }).then(|| (ahead.map(|x| -x), -(at + c.far_m)));
    view.clips.iter().map(|c| (c.normal, c.offset_m)).chain([(ahead, at + c.near_m)]).chain(far).collect()
}

/// What the manifest says about the light of a picture in the realistic look.
fn lit(still: &shot::Still) -> Vec<(String, V)> {
    let Some(light) = still.light else { return Vec::new() };
    let m = Material::default();
    let material = obj([
        ("base_linear", V::Arr(m.base.iter().map(|x| V::Num(f64::from(*x))).collect())),
        ("metal", V::Num(f64::from(m.metal))),
        ("roughness", V::Num(f64::from(m.rough))),
        ("normals_averaged", V::Bool(m.averaged)),
        ("measured", V::Bool(false)),
    ]);
    vec![
        ("look".to_owned(), text("realistic")),
        ("material".to_owned(), material),
        ("light_level".to_owned(), text(light.level.as_str())),
        ("light_directions".to_owned(), V::Num(light.done.into())),
    ]
}

/// The event of a dry run. Nothing is rendered or stored, so there is no digest in it, but what is
/// doubtful is known before.
fn planned(command: &str, notes: V) -> Result<Event, BusError> {
    let body = obj([("domain", text(DOMAIN)), ("command", text(command)), ("notes", notes)]);
    Ok(Event::new(EventType::new(OPERATION)?, body))
}

/// What every command that draws needs.
struct Shared {
    viewer: Interactive,
    initial: Arc<Store>,
    scan: Option<Arc<Host>>,
    ids: SharedSource,
    policy: RecordingPolicy,
    encoder: Option<VideoEncoder>,
    poses: Arc<Poses>,
}
/// Makes the video encoder of this host. The workspace has none of its own (D-073).
pub type VideoEncoder = fn() -> Box<dyn SegmentEncoder>;
/// Every picture that shows a colour map stands on the same grey (D-094): on another ground some bands,
/// the outline or the mark of no data could be taken for it.
fn background(asked: Option<&str>, mapped: bool) -> Result<Background, BusError> {
    let map = Background::Solid(MAP_BACKGROUND);
    let asked = asked.filter(|b| *b != "theme" || !mapped);
    let found = asked.map(|b| Background::parse(b).ok_or_else(|| bad("bad background"))).transpose()?;
    match found {
        Some(other) if mapped && other != map => Err(bad("a picture with a colour map stands on solid:#c8c8c8")),
        Some(other) => Ok(other),
        None if mapped => Ok(map),
        None => Ok(shot::THEME),
    }
}
impl Shared {
    fn new(parts: &ProjectParts, id: String) -> Self {
        let poses = Arc::new(Poses::of(parts));
        Self {
            viewer: Interactive::new(parts, id, Arc::clone(&poses)),
            initial: Arc::clone(&parts.free.viewport),
            scan: parts.scan.clone(),
            ids: Arc::clone(&parts.ids),
            policy: parts.free.capture_policy,
            encoder: parts.free.video_encoder,
            poses,
        }
    }

    fn views(&self, state: &dyn StateView) -> Result<Store, BusError> {
        views::snapshot(state, &self.initial)
    }

    /// The states of the views that a command names. A `fit:` view hides nothing by itself.
    fn named(&self, names: &[&str], store: &Store) -> Result<Vec<ViewState>, BusError> {
        let of = |name: &&str| match name.strip_prefix("fit:") {
            Some(_) => Ok(default_view_state(1, 1)),
            None => Ok(views::interactive::view_state(store, &obj([("view", text(name))]))?.1),
        };
        names.iter().map(of).collect()
    }

    /// `views` say what is hidden, as in the window. A field that is asked for by name is shown anyway.
    fn subject(
        &self,
        field: Option<&str>,
        views: &[ViewState],
        [with_legend, with_labels]: [bool; 2],
        state: &dyn StateView,
        ctx: &HandlerCtx,
        read: &mut Option<Snapshot>,
    ) -> Result<Subject, HandlerError> {
        if let Some(field) = field {
            // Reading the project repeats its comparisons, so once is enough for all parts.
            let snapshot = match read {
                Some(snapshot) => snapshot,
                None => {
                    let host = self.scan.as_ref().ok_or_else(|| missing("scan project not open"))?;
                    read.insert(host.snapshot(state, ctx.cancel())?)
                }
            };
            let field = Uuid::parse(field).map_err(|_| bad("unknown_field"))?;
            let placed = placed::of(field, snapshot, &self.poses, state, ctx)?.ok_or_else(|| missing(DELETED))?;
            if !placed::is_current(field, snapshot, state)? {
                return Err(missing(CHANGED).into());
            }
            let set = with_labels.then(|| label_set::of(state)).transpose()?;
            return Ok(field_subject(field, with_legend, set, snapshot, placed, &|| ctx.cancel().is_cancelled())?);
        }
        if with_legend {
            return Err(bad("legend needs field").into());
        }
        if with_labels {
            return Err(bad("labels need field: they are drawn on the comparison that they were read from").into());
        }
        let (targets, colours) = self.viewer.pictured(state, ctx, views)?;
        if targets.is_empty() {
            let all = self.viewer.pictured(state, ctx, &[default_view_state(1, 1)])?.0;
            let why = if all.is_empty() { NOTHING } else { HIDDEN };
            return Err(missing(&format!("nothing to show: {why}")).into());
        }
        let (scene, ids) = views::interactive::scene(&targets, &colours)?;
        let mut about = BTreeMap::new();
        // What the colours are drawn on: a field measured on other samples than these is not shown.
        let coloured = |id: &Uuid| {
            let count = |t: &fid_pick::Target| views::interactive::samples(&t.geometry);
            targets.get(id).map(count) == colours.get(id).map(|c| c.len() as u64)
        };
        let shown = |(id, _): &(&Uuid, &Vec<Shade>)| coloured(id);
        let mapped = colours.iter().any(|c| shown(&c));
        let (mut notes, mut hints) = (None, Vec::new());
        let (mut metal, mut metal_words) = (BTreeMap::new(), Vec::new());
        let mut below = BTreeMap::new();
        if let (Some(host), true) = (&self.scan, mapped) {
            let snapshot = host.snapshot(state, ctx.cancel())?;
            let (mut said, records) = placed::of_all(&snapshot, &coloured, &self.poses, state, ctx)?;
            about.insert("alignments".to_owned(), records);
            let (mut facts, mut maps, mut words) = (Vec::new(), Vec::new(), Vec::new());
            for (id, shades) in colours.iter().filter(shown) {
                let surface = scene.meshes.iter().any(|m| m.entity == *id);
                let of = |field: &&Uuid| matches!(snapshot.project.elements.get(field), Some(Element::Field { actual, .. }) if actual == id);
                // Of several fields of one element the one whose map was set last is shown.
                let field = snapshot.map_order.iter().rfind(of).ok_or_else(|| missing("unknown_color_map"))?;
                let (map, digest, shading) = shaded(&snapshot, field, &|| ctx.cancel().is_cancelled())?;
                let mut counted = Facts::of(shades, shading.limits, surface);
                counted.unjudged = snapshot.unjudged.get(field).copied();
                let shown = maps::record([id, field], digest, map, &shading, &counted, &snapshot.project);
                maps.push(shown.ok_or_else(|| missing("unknown_color_map"))?);
                facts.push((id, name_of(id, state), counted, map.input().display_unit));
                if let Some(sentence) = snapshot.reversed.get(field).filter(|x| !said.iter().any(|s| **s == ***x)) {
                    said.insert(0, sentence.to_string());
                }
                let of = Metal::of(&shading, surface);
                metal.insert(*id, of);
                below.insert(*id, Below::of(&shading, surface));
                words.push(legend::metal_line(of, map, &shading).map_err(Refusal::from)?);
            }
            about.insert("maps".to_owned(), V::Arr(maps));
            let pen = Pen::new().map_err(Refusal::from)?;
            let names = told_apart(facts.iter().map(|(id, name, ..)| (**id, written(name, &pen, **id))).collect());
            let named = names.into_iter().zip(facts).map(|(name, (_, _, facts, unit))| (name, facts, unit));
            let named: Vec<_> = named.collect();
            for (name, facts, unit) in &named {
                let Some(points) = facts.unjudged else { continue };
                for note in points.notes(*unit).map_err(Refusal::from)? {
                    said.push(if named.len() > 1 { format!("{name}: {note}") } else { note });
                }
                if points.far > 0 && hints.is_empty() {
                    hints.push(Unjudged::COMPARE_AGAIN.to_owned());
                }
            }
            for ((name, ..), line) in named.iter().zip(words) {
                metal_words.extend(line.map(|l| if named.len() > 1 { format!("{name}: {l}") } else { l }));
            }
            let facts = legend::fact_lines(&named).map_err(Refusal::from)?;
            notes = Some(Notes { said, facts, pen });
        }
        let mut subject = Subject {
            scene,
            ids,
            colormap: None,
            legend: None,
            notes,
            metal,
            below,
            metal_words,
            about,
            mapped,
            hints: Vec::new(),
            fields: vec![],
            corner: None,
            labels: None,
        };
        hints.iter().for_each(|h| subject.hint(h));
        Ok(subject)
    }

    /// A viewport, a saved view, or `fit:<standard view>`: everything shown fills the part of the
    /// picture that the legend leaves free. `loose` leaves room for a camera that moves: a sphere around all.
    fn view(
        &self,
        name: &str,
        store: &Store,
        parts: &[Subject],
        size: [u32; 2],
        loose: bool,
    ) -> Result<ViewState, BusError> {
        let subject = parts.first().ok_or_else(|| missing(&format!("nothing to show: {NOTHING}")))?;
        let mut view = if let Some(which) = name.strip_prefix("fit:") {
            let (dir, up) = if which == best::NAME {
                let corner = subject.corner.as_ref();
                let corner = corner.ok_or_else(|| bad("fit:best is for one picture; a film names its views"))?;
                (corner.looks, [0., 0., 1.])
            } else {
                let which = StdView::ALL.into_iter().find(|v| v.as_str() == which);
                which.ok_or_else(|| bad("UnknownView"))?.local_dir_and_up()
            };
            fitted((dir, up), parts, size, loose)?
        } else {
            views::interactive::view_state(store, &obj([("view", text(name))]))?.1
        };
        view.viewport.width_px = size[0];
        view.viewport.height_px = size[1];
        subject.bind(&mut view)?;
        Ok(view)
    }
}

/// Everything shown fills the part of the picture that the legend leaves free, seen along `dir` with `up` above.
fn fitted((dir, up): (Point, Point), parts: &[Subject], size: [u32; 2], loose: bool) -> Result<ViewState, BusError> {
    let points: Vec<_> = parts.iter().flat_map(Subject::points).collect();
    let sphere = BoundingSphere::from_points(&points).ok_or_else(|| missing(&format!("nothing to show: {NOTHING}")))?;
    let mut view = around((dir, up), sphere, size);
    let c = &mut view.camera;
    let seen = [*c];
    let cloud = if loose {
        framing::Cloud::of(framing::around(sphere.center_m, sphere.radius_m))
    } else {
        framing::Cloud::of(points.into_iter())
    };
    framing::closer(c, &seen, &cloud, size, reserved(parts, size).map_err(|r| r.0)?);
    Ok(view)
}

/// A view of a sphere along `dir`.
fn around((dir, up): (Point, Point), sphere: BoundingSphere, size: [u32; 2]) -> ViewState {
    let mut view = default_view_state(size[0], size[1]);
    view.camera.eye_m = dir.map(|d| -d);
    view.camera.target_m = [0.; 3];
    view.camera.up = up;
    view.camera = fit_camera(&view.camera, sphere, view.viewport);
    view
}

struct Animation(Shared);
impl Animation {
    fn run(
        &self,
        state: &dyn StateView,
        params: &V,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let args = Args::of(params)?;
        allowed(&self.0.policy, MediaKind::Screenshot)?;
        let fps = args.count("video_fps")?;
        if fps.is_some() {
            allowed(&self.0.policy, MediaKind::ViewportVideo)?;
        }
        // Refused before anything is rendered: there is no video without somebody to encode it.
        let video = match (fps, self.0.encoder) {
            (None, _) => None,
            (Some(fps), Some(encoder)) => Some((fps, encoder())),
            (Some(_), None) => return Err(missing("NoVideoEncoder: this build cannot encode video").into()),
        };
        let size = [args.size("width")?, args.size("height")?];
        let mut format = Format {
            width: size[0],
            height: size[1],
            background: Background::parse(args.text("background")?.unwrap_or("theme"))
                .ok_or_else(|| bad("bad background"))?,
            supersample: args.count("supersample")?.unwrap_or(1),
            look: args.look()?,
            hollows: HOLLOWS,
            contact_shadow: args.contact_shadow(false)?,
        };
        let all_colours = args.all_colours(format.look)?;
        if !size.iter().all(|v| shot::SIDE_PX.contains(v)) {
            return Err(bad("SizeExceedsAdapterLimit").into());
        }
        // Everything that can be refused is refused before the first pixel.
        let turntable = args.flag("turntable")?;
        let path = match args.0.get("views") {
            None => None,
            Some(V::Arr(list)) => Some(
                list.iter()
                    .map(|v| if let V::Str(s) = v { Ok(s.as_str()) } else { Err(bad("InvalidParams")) })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(_) => return Err(bad("InvalidParams").into()),
        };
        let each = args.count("frames_per_segment")?;
        let given = |keys: &[&str]| keys.iter().any(|k| args.0.contains_key(*k));
        let total = match (&path, turntable) {
            (None, true) if !given(&["frames_per_segment"]) => u64::from(args.size("frames")?),
            (Some(views), false) if !given(&["axis", "angle", "frames", "start_view"]) => {
                (views.len() as u64).saturating_sub(1) * u64::from(each.ok_or_else(|| bad("InvalidParams"))?)
            }
            _ => return Err(bad("give either turntable or views").into()),
        };
        // What is rendered counts, not only what is kept of it.
        let [w, h] = size.map(|v| v.saturating_mul(format.supersample));
        let count = anim::check_size(total, w, h).map_err(Refusal::from)?;
        let axis = Axis::parse(args.text("axis")?.unwrap_or("0,0,0:0,0,1")).map_err(Refusal::from)?;
        let angle = anim::parse_angle(args.text("angle")?.unwrap_or("360")).map_err(Refusal::from)?;

        let fields = match args.0.get("fields") {
            None => vec![args.text("field")?],
            Some(V::Arr(list)) if !given(&["field"]) && (2..=MAX_PARTS).contains(&list.len()) => list
                .iter()
                .map(|v| if let V::Str(s) = v { Ok(Some(s.as_str())) } else { Err(bad("InvalidParams")) })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(bad("give either field or two to eight fields").into()),
        };
        if fields.len() > count as usize {
            return Err(bad("more fields than frames").into());
        }
        let legend = args.flag("legend")?;
        let mut read = None;
        let store = self.0.views(state)?;
        let looks = match &path {
            None => self.0.named(&[args.text("start_view")?.unwrap_or("main")], &store)?,
            Some(names) => self.0.named(names, &store)?,
        };
        let mut parts = fields
            .iter()
            .map(|f| self.0.subject(*f, &looks, [legend, false], state, ctx, &mut read))
            .collect::<Result<Vec<_>, _>>()?;
        if format.look == Look::Realistic {
            parts.iter_mut().try_for_each(|p| p.realistic(all_colours))?;
        }
        if args.flag("mark_below_nominal")? {
            parts.iter_mut().try_for_each(Subject::mark_below)?;
        }
        let framed = match &path {
            None => args.text("start_view")?.is_some_and(|n| n.starts_with("fit:")),
            Some(names) => names.iter().any(|n| n.starts_with("fit:")),
        };
        if framed {
            parts.iter_mut().for_each(Subject::look_for_strays);
        }
        // Frame of the sequence at which each field begins: equal parts, to the frame.
        let begin = |part: usize| part * count as usize / fields.len();
        let cameras = match &path {
            None => {
                let name = args.text("start_view")?.unwrap_or("main");
                let mut start = self.0.view(name, &store, &parts, size, true)?;
                if name.starts_with("fit:") {
                    // All parts of the sequence, all around.
                    let (total, looked) = framing::turn(angle, count);
                    let seen = anim::turntable(&start, &axis, total, looked).map_err(Refusal::from)?;
                    let seen: Vec<_> = seen.iter().map(|v| v.camera).collect();
                    let cloud = framing::Cloud::of(parts.iter().flat_map(Subject::points));
                    framing::closer(&mut start.camera, &seen, &cloud, size, reserved(&parts, size)?);
                }
                anim::turntable(&start, &axis, angle, count).map_err(Refusal::from)?
            }
            Some(names) => {
                // Views that were framed here have the part beside the legend, and it stays there.
                let points: Vec<_> = parts.iter().flat_map(Subject::points).collect();
                let around = names.iter().all(|n| n.starts_with("fit:")).then(|| BoundingSphere::from_points(&points));
                let around = around.flatten().map(|s| s.center_m);
                let views =
                    names.iter().map(|n| self.0.view(n, &store, &parts, size, true)).collect::<Result<Vec<_>, _>>()?;
                anim::path(&views, each.unwrap_or(2), around).map_err(Refusal::from)?
            }
        };
        format.background = background(args.text("background")?, parts.iter().any(|p| p.mapped))?;
        // The same in the whole film, also when only one of its parts is compared.
        format.contact_shadow = args.contact_shadow(parts.iter().any(|p| p.mapped))?;
        for (i, part) in parts.iter_mut().enumerate() {
            let end = if i + 1 < fields.len() { begin(i + 1) } else { cameras.len() };
            let seen = cameras.get(begin(i)..end).unwrap_or_default();
            if format.look == Look::Realistic {
                part.realistic_in(seen, &format)?;
            }
            part.backs_in(seen, &|| ctx.cancel().is_cancelled())?;
        }
        let named = match &path {
            None => !framed,
            Some(names) => names.iter().any(|n| !n.starts_with("fit:")),
        };
        if named {
            for (i, part) in parts.iter_mut().enumerate() {
                let end = if i + 1 < fields.len() { begin(i + 1) } else { cameras.len() };
                part.look_behind_panel(cameras.get(begin(i)..end).unwrap_or_default())?;
            }
        }
        for (i, part) in parts.iter().enumerate() {
            let end = if i + 1 < fields.len() { begin(i + 1) } else { cameras.len() };
            let views = cameras.get(begin(i)..end).unwrap_or_default();
            part.has_to_be_seen(views, Some(begin(i)), &|| ctx.cancel().is_cancelled())?;
        }
        for (part, view) in parts.iter().flat_map(|p| cameras.first().map(|v| (p, v))) {
            format.supersample = format.supersample.max(part.supersample(view, format.look)?);
        }
        let [w, h] = size.map(|v| v.saturating_mul(format.supersample));
        anim::check_size(total, w, h).map_err(Refusal::from)?;
        let notes = notes_of(&parts);
        if dry_run {
            return Ok((vec![planned(RENDER_ANIMATION, notes)?], None));
        }
        parts.iter_mut().for_each(|p| p.enlarge_points(format.supersample));
        let host = self.0.scan.as_ref().ok_or_else(|| missing("scan project not open"))?;
        let blobs = host.store().blobs();
        let mut refs = Vec::new();
        let mut put = |bytes: &[u8]| -> Result<Digest, BusError> {
            let d = Digest::from_bytes(blobs.put_blob(bytes).map_err(|_| storage("StorageFull"))?);
            refs.push(d);
            Ok(d)
        };
        let recording = {
            let (ms, bits) = self
                .0
                .ids
                .lock()
                .map_err(|_| storage("id source"))?
                .draw_v7()
                .map_err(|e| storage(&format!("recording id: {e}")))?;
            uuid_v7(ms, &bits).map_err(|e| storage(&format!("recording id: {e}")))?
        };
        let mut video = video.map(|(fps, encoder)| {
            let params =
                EncodeParams { width: size[0], height: size[1], preset: Preset::Quality, fps_hint: fps, threads: 0 };
            (fps, SegmentWriter::new(encoder, params, recording.to_string(), Source::Animation))
        });
        let epoch = crate::host_time().mono_ns;
        let mut segments: Vec<V> = Vec::new();
        let mut renderer = Renderer::new(false).map_err(|e| Refusal::from(ShotError::Render(e)))?;
        let mut frames = Vec::with_capacity(cameras.len());
        let mut base: Option<shot::Still> = None;
        // A flat part that turns has a frame in which only its edge is seen. That is no fault of the film.
        let mut empty = Vec::new();
        for (i, mut view) in cameras.into_iter().enumerate() {
            if ctx.cancel().is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            let part = (0..fields.len()).rev().find(|p| begin(*p) <= i).unwrap_or(0);
            let subject = parts.get_mut(part).ok_or_else(|| bad("InvalidParams"))?;
            subject.bind(&mut view)?;
            let fixed = subject.scene.meshes.len();
            subject.draw_legend(&view)?;
            let still = shot::still(&mut renderer, &subject.scene, fixed, &view, format).map_err(Refusal::from)?;
            subject.scene.meshes.truncate(fixed);
            if !still.shows_parts {
                empty.push(i);
            }
            let image = put(&shot::png(&still).map_err(Refusal::from)?)?;
            frames.push(Frame { image, render: still.render.image_sha256, view });
            if let Some((fps, writer)) = &mut video {
                let mono_ns = epoch + i as u64 * 1_000_000_000 / u64::from(*fps);
                let frame = TimedFrame { rgba: still.rgba.as_slice().into(), width: size[0], height: size[1], mono_ns };
                let done = writer.push(&frame, FrameMeta::default()).map_err(|e| bad(&format!("video: {e:?}")))?;
                if let Some(s) = done {
                    segments.push(keep(s, &mut put)?);
                }
            }
            base.get_or_insert(still);
        }
        if let Some((_, writer)) = &mut video {
            if let Some(s) = writer.finish().map_err(|e| bad(&format!("video: {e:?}")))? {
                segments.push(keep(s, &mut put)?);
            }
        }
        let first = base.ok_or_else(|| bad("NoFrames"))?;
        if empty.len() == frames.len() {
            return Err(missing(&format!("nothing to show: {EDGE}")).into());
        }
        let (mut notes, mut empty_frames) = (notes, V::Null);
        if let (Some(i), V::Arr(said)) = (empty.first(), &mut notes) {
            let said_of =
                format!("{} of {} frames show nothing, the first is frame {i}: {EDGE}", empty.len(), frames.len());
            said.push(text(&said_of));
            empty_frames = V::Arr(empty.iter().map(|i| V::Num(*i as f64)).collect());
        }
        let light = lit(&first);
        let first = first.render;
        let scenes = parts.iter().map(|p| p.scene.digest()).collect::<Vec<_>>();
        let mut about = if parts.len() == 1 {
            parts.pop().map(|p| p.about).unwrap_or_default()
        } else {
            let part = |(i, p): (usize, Subject)| {
                let mut about = p.about;
                about.insert("first_frame".into(), V::Num(begin(i) as f64));
                about.insert("frame_count".into(), V::Num((begin(i + 1) - begin(i)) as f64));
                about.insert("scene_digest".into(), text(p.scene.digest().as_str()));
                V::Obj(about)
            };
            BTreeMap::from([("parts".to_owned(), V::Arr(parts.into_iter().enumerate().map(part).collect()))])
        };
        // Of the geometry: the legend is placed anew in every frame.
        if let [scene] = scenes.as_slice() {
            about.insert("scene_digest".into(), text(scene.as_str()));
        }
        let mut request = args.0.clone();
        // How the frames are played back is not part of the sequence.
        request.remove("video_fps");
        about.extend([
            ("request".to_owned(), V::Obj(request)),
            ("width".to_owned(), V::Num(size[0].into())),
            ("height".to_owned(), V::Num(size[1].into())),
            ("supersample".to_owned(), V::Num(format.supersample.into())),
            ("kernel_manifest".to_owned(), text(&digest_name(&crate::NO_KERNEL_MANIFEST))),
            ("adapter".to_owned(), text(&first.adapter)),
            ("tier".to_owned(), text(&format!("{:?}", first.tier))),
        ]);
        about.extend(light);
        if empty_frames != V::Null {
            about.insert("empty_frames".to_owned(), empty_frames);
        }
        let bytes = anim::manifest(about, &frames).ok_or_else(|| storage("manifest"))?;
        let manifest = put(&bytes)?;
        let mut result = BTreeMap::from([
            ("manifest_digest".to_owned(), text(manifest.as_str())),
            ("frame_count".to_owned(), V::Num(f64::from(count))),
            ("notes".to_owned(), notes),
        ]);
        if !segments.is_empty() {
            result.insert("recording_id".into(), text(&recording.to_string()));
            result.insert("segments".into(), V::Arr(segments));
        }
        let mut body = BTreeMap::from([
            ("domain".to_owned(), text(DOMAIN)),
            ("command".to_owned(), text(RENDER_ANIMATION)),
            ("blob_refs".to_owned(), references(&refs, blobs)?),
        ]);
        body.extend(result.clone());
        Ok((vec![Event::new(EventType::new(OPERATION)?, V::Obj(body))], Some(V::Obj(result))))
    }
}

fn digest_name(d: &fid_canon::Digest) -> String {
    Digest::from_bytes(d.0).as_str().to_owned()
}

/// The entry names every stored object, in groups when there are too many for one entry.
pub(crate) fn references(all: &[Digest], blobs: &dyn ChunkStore) -> Result<V, BusError> {
    let mut all = all.to_vec();
    all.sort_unstable();
    all.dedup();
    let mut out = Vec::new();
    if all.len() <= fid_journal::append::MAX_BLOBS / 2 {
        out = all;
    } else {
        for group in all.chunks(fid_store::cas::MAX_REFERENCES) {
            let bytes = fid_store::cas::reference_group(group).map_err(|_| storage("reference group"))?;
            out.push(Digest::from_bytes(blobs.put_blob(&bytes).map_err(|_| storage("StorageFull"))?));
        }
    }
    Ok(V::Arr(out.iter().map(|d| text(d.as_str())).collect()))
}

fn keep(s: Finished, put: &mut dyn FnMut(&[u8]) -> Result<Digest, BusError>) -> Result<V, BusError> {
    if (put(&s.webm)?, put(&s.manifest)?) != (s.segment_digest, s.manifest_digest) {
        return Err(storage("segment digest"));
    }
    Ok(obj([
        ("seq", V::Num(s.seq.into())),
        ("segment", text(s.segment_digest.as_str())),
        ("manifest", text(s.manifest_digest.as_str())),
    ]))
}

impl Handler for Animation {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Animation::run(self, view, p.value(), ctx, false).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        Animation::run(self, view, p.value(), ctx, false)
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = Animation::run(self, view, p.value(), ctx, caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, result))
    }
}

/// `capture.attach_segment@1`: the segment and its manifest are in the store and belong together.
struct Attach(Option<Arc<Host>>);
impl Handler for Attach {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let args = Args::of(p.value())?;
        let digest = |key: &str| Digest::parse(args.need(key)?).map_err(|_| bad("bad digest"));
        let (segment, manifest) = (digest("segment")?, digest("manifest")?);
        let host = self.0.as_ref().ok_or_else(|| missing("scan project not open"))?;
        let blobs = host.store().blobs();
        let unknown = |_| missing("UnknownMedia");
        // The read checks the bytes against the digest.
        blobs.read_object(&segment, fid_capture_video::encode::MAX_SEGMENT_BYTES).map_err(unknown)?;
        let raw = blobs.read_object(&manifest, MAX_MANIFEST).map_err(unknown)?;
        let said = fid_canon::parse_with_limits(&raw, raw.len(), 8).map_err(|_| bad("bad segment manifest"))?;
        let said = Args::of(&said)?;
        if said.need("format")? != SEGMENT_FORMAT
            || said.need("segment_sha256")? != segment.as_str()
            || said.need("recording_id")? != args.need("recording_id")?
            || said.need("source")? != args.need("source")?
            || said.size("seq")? != args.size("seq")?
        {
            return Err(bad("the segment manifest says something else").into());
        }
        let mut body = args.0.clone();
        body.insert("domain".into(), text(DOMAIN));
        body.insert("command".into(), text(ATTACH_SEGMENT));
        body.insert("blob_refs".into(), V::Arr(vec![text(segment.as_str()), text(manifest.as_str())]));
        let result = obj([("segment", text(segment.as_str()))]);
        Ok((vec![Event::new(EventType::new(OPERATION)?, V::Obj(body))], Some(result)))
    }
}

/// `capture.attach_track_segment@1`: the stored file is the view-track segment that the call names.
struct AttachTrack(Option<Arc<Host>>);
impl Handler for AttachTrack {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let args = Args::of(p.value())?;
        let segment = Digest::parse(args.need("segment")?).map_err(|_| bad("bad digest"))?;
        let host = self.0.as_ref().ok_or_else(|| missing("no project store"))?;
        let max = sample::MAX_SEGMENT_BYTES as u64;
        let raw = host.store().blobs().read_object(&segment, max).map_err(|_| missing("UnknownMedia"))?;
        let (recording, viewport, seq) = sample::check(&raw).map_err(|_| bad("bad view track"))?;
        if recording != args.need("recording_id")? || viewport != args.need("viewport")? || seq != args.size("seq")? {
            return Err(bad("the view track says something else").into());
        }
        let mut body = args.0.clone();
        body.insert("domain".into(), text(DOMAIN));
        body.insert("command".into(), text(ATTACH_TRACK));
        body.insert("blob_refs".into(), V::Arr(vec![text(segment.as_str())]));
        let result = obj([("segment", text(segment.as_str()))]);
        Ok((vec![Event::new(EventType::new(OPERATION)?, V::Obj(body))], Some(result)))
    }
}

/// `capture.verify_media@1`: reads the journal and the store, changes nothing.
struct Verify(Option<Arc<Host>>);
impl Handler for Verify {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let host = self.0.as_ref().ok_or_else(|| missing("no project store"))?;
        let recording = Args::of(p.value())?.need("recording")?;
        match verify_recording(host.store(), crate::compose::RECORD_STREAM, recording) {
            Ok(report) => Ok((vec![], Some(report))),
            Err(VerifyError::UnknownRecording) => Err(missing("UnknownRecording").into()),
            Err(VerifyError::Storage(e)) => Err(storage(&e).into()),
        }
    }
}

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    label_set::register(set, parts)?;
    for def in fid_view_defs::capture::command_defs().map_err(|_| bad("capture declarations"))? {
        let id = format!("{}@{}", def.id, def.major);
        let handler: Box<dyn Handler> = if id == ATTACH_SEGMENT {
            Box::new(Attach(parts.scan.clone()))
        } else if id == TAKE_SCREENSHOT {
            Box::new(still::Screenshot(Shared::new(parts, id)))
        } else if id == EXPORT_MEDIA {
            Box::new(export::Export::new(parts))
        } else if id == ATTACH_TRACK {
            Box::new(AttachTrack(parts.scan.clone()))
        } else if matches!(id.as_str(), START_RECORDING | STOP_RECORDING | GET_RECORDING_STATUS) {
            Box::new(session::Session::new(parts, id))
        } else if id == VERIFY_MEDIA {
            Box::new(Verify(parts.scan.clone()))
        } else {
            Box::new(Animation(Shared::new(parts, id)))
        };
        set.register(def, handler)?;
    }
    Ok(())
}

/// The attachments that follow a committed animation: one internal call per segment, in order,
/// on the port that rendered it, so each is an entry of the same principal.
pub(crate) fn attachments(call: &BusCall, reply: &ApiReply) -> Vec<BusCall> {
    let ApiReply::Committed { result: Some(V::Obj(result)), .. } = reply else { return vec![] };
    if call.dry_run || call.command.as_str() != RENDER_ANIMATION {
        return vec![];
    }
    let (Some(recording), Some(V::Arr(segments))) = (result.get("recording_id"), result.get("segments")) else {
        return vec![];
    };
    let Ok(command) = CommandId::parse(ATTACH_SEGMENT) else { return vec![] };
    segments
        .iter()
        .filter_map(|s| {
            let V::Obj(mut params) = s.clone() else { return None };
            params.insert("recording_id".into(), recording.clone());
            params.insert("source".into(), text(Source::Animation.as_str()));
            Some(BusCall { command: command.clone(), params: V::Obj(params), dry_run: false })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use fid_geo_frame::Rigid;
    use fid_geo_types::{FrameRef, GeometryElement, Mesh};
    use fid_overlay::cmap::shade::Class;
    use fid_view::draw::Paint;

    /// A part of these triangles or points, with a line of notes or without.
    fn shown(corners: &[[Point; 3]], points: &[Point], with_text: bool) -> Subject {
        use fid_view::draw::{MeshDisplayMode, Vertex};
        let id = Uuid::from_u128(7);
        let triangle = |i: u32| Triangle {
            id: [1, i],
            corners: [3 * i, 3 * i + 1, 3 * i + 2],
            colour: [0.5; 3],
            paint: Paint::Lit,
        };
        let mesh = fid_view::draw::Mesh {
            entity: id,
            vertices: corners.iter().flatten().map(|p| Vertex::at(*p, [0., 0., 1.])).collect(),
            triangles: (0..corners.len() as u32).map(triangle).collect(),
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        };
        let sprite = |(i, p): (u32, &Point)| Sprite { id: [2, i], position: *p, colour: [0.5; 3], size_px: 5 };
        let notes =
            with_text.then(|| Notes { said: vec!["not aligned".into()], facts: vec![], pen: Pen::new().unwrap() });
        Subject {
            scene: Scene {
                meshes: vec![mesh],
                points: vec![(Uuid::from_u128(8), (0..).zip(points).map(sprite).collect())],
                lines: vec![],
            },
            ids: IdTable::new(),
            colormap: None,
            legend: None,
            notes,
            metal: BTreeMap::new(),
            below: BTreeMap::new(),
            metal_words: vec![],
            about: BTreeMap::new(),
            mapped: false,
            hints: vec![],
            fields: vec![],
            corner: None,
            labels: None,
        }
    }
    /// What the best corner cannot show is said, above and below nominal each by its name.
    #[test]
    fn what_the_best_corner_does_not_show_is_said() {
        let down = |h: f64, z: f64| [[-h, -h, z], [h, -h, z], [0., h, z]];
        let mut s = shown(&[down(1., 0.), down(1., 1.)], &[], false);
        let place = |z: f64| best::Place { at: [0.1, 0., z], outward: Some([0., 0., 1.]) };
        let mut facing = best::Facing::default();
        let extreme = |place, deviation_m| best::Extreme { place, deviation_m, field: Uuid::from_u128(9) };
        let away = best::Place { outward: Some([0., 0., -1.]), ..place(1.) };
        facing.extremes = vec![extreme(place(0.), -0.003), extreme(away, 0.002), extreme(place(1.), 0.001)];
        let view = from_above(5., Projection::Ortho { height_m: 6. });
        assert!(s.tell_corner(&facing, &view).unwrap().is_none(), "nobody asked for the best corner");
        s.corner = facing.corner(&s.scene, &|| false).unwrap();
        let V::Obj(told) = s.tell_corner(&facing, &view).unwrap().unwrap() else { panic!() };
        let V::Arr(places) = &told["places"] else { panic!() };
        let sight = |p: &V| if let V::Obj(p) = p { p["sight"].clone() } else { panic!() };
        assert_eq!(places.iter().map(sight).collect::<Vec<_>>(), ["hidden", "far_side", "seen"].map(text));
        assert_eq!(
            s.hints,
            [
                "something stands in front of the largest deviation below nominal",
                "the largest deviation above nominal is on the far side of the part",
            ]
        );
    }

    /// Points are too small for lines: they stay as they are, and the picture says so. Colours that stand on both sides
    /// of nominal are refused.
    #[test]
    fn a_picture_says_that_points_have_no_lines() {
        use fid_overlay::cmap::shade::{KeyBand, Pattern};
        let band = |c, from, to| KeyBand { colour: [c; 3], from, to, count: Some(1), pattern: Pattern::Plain };
        let map = |last| {
            let key = vec![band(10, None, Some(-0.1)), band(90, Some(-0.1), Some(0.1)), band(last, Some(0.1), None)];
            Below::of(&Shading { samples: vec![], key, no_data: 0, limits: Limits::default() }, false)
        };
        let cloud = Uuid::from_u128(8);
        let mut s = shown(&[], &[[0.; 3]], true);
        (s.mapped, s.below) = (true, BTreeMap::from([(cloud, map(200))]));
        assert!(s.mark_below().is_ok());
        assert_eq!(s.notes.unwrap().facts, [side::POINTS]);
        let mut s = shown(&[], &[[0.; 3]], true);
        (s.mapped, s.below) = (true, BTreeMap::from([(cloud, map(10))]));
        let why = format!("{:?}", s.mark_below().unwrap_err());
        assert!(why.contains("same colour above and below nominal"), "{why}");
        // What has no values cannot be above or below.
        let why = format!("{:?}", shown(&[], &[[0.; 3]], true).mark_below().unwrap_err());
        assert!(why.contains("mark_below_nominal needs a comparison"), "{why}");
    }

    /// Looks down at the plane z = 0 from `up` metres.
    fn from_above(up: f64, projection: Projection) -> ViewState {
        let mut view = default_view_state(800, 600);
        (view.camera.eye_m, view.camera.target_m, view.camera.up) = ([0., 0., up], [0.; 3], [0., 1., 0.]);
        (view.camera.near_m, view.camera.far_m, view.camera.projection) = (0.01, 100., projection);
        view
    }

    /// What the renderer would draw is not refused, and what it would not is.
    #[test]
    fn what_can_be_seen_is_known_before_it_is_drawn() {
        let lens = Projection::Perspective { fov_y_rad: 0.8 };
        let ortho = |height_m| Projection::Ortho { height_m };
        let why = |s: &Subject, v: &ViewState| s.unseen(v, &mut Vec::new()).unwrap();
        let one = |h: f64| [[-h, -h, 0.], [h, -h, 0.], [0., h, 0.]];
        // In perspective there is no far end; without it there is one.
        let wide = shown(&[one(30.)], &[], false);
        assert_eq!(why(&wide, &from_above(150., lens)), None);
        assert_eq!(why(&wide, &from_above(150., ortho(100.))), Some(OUTSIDE));
        assert_eq!(why(&wide, &from_above(50., ortho(100.))), None);
        // One triangle larger than the picture, none of whose corners is in it; one behind the camera.
        for with_text in [false, true] {
            assert_eq!(why(&shown(&[one(500.)], &[], with_text), &from_above(2., lens)), None);
        }
        let behind = [[[-1., -1., 5.], [1., -1., 5.], [0., 1., 5.]]];
        assert_eq!(why(&shown(&behind, &[], false), &from_above(2., lens)), Some(OUTSIDE));
        // Too small, and nothing at all to see through.
        assert_eq!(why(&shown(&[one(0.001)], &[], false), &from_above(10., lens)), Some(SMALL));
        let mut faint = from_above(50., ortho(100.));
        let alpha = |alpha| fid_view::state::TransparencyEntry { entity: Uuid::from_u128(7), alpha };
        faint.transparency = vec![alpha(0.001)];
        assert_eq!(why(&wide, &faint), Some(HIDDEN));
        faint.transparency = vec![alpha(0.02)];
        assert_eq!(why(&wide, &faint), None);

        // One metre has 100 pixels here. The text is at the lower left; a large triangle that has two corners under
        // it and one beside it can be seen, one that has all corners under it cannot.
        let flat = from_above(5., ortho(6.));
        let text = shown(&[], &[], true).panel(&flat).unwrap().unwrap();
        let place = |[x, y]: [f64; 2]| [(x - 400.) / 100., (300. - y) / 100., 0.];
        let [l, t, w, h] = text;
        let under = [[l + 2., t + 2.], [l + w - 2., t + 2.], [l + 2., t + h - 2.]].map(place);
        assert_eq!(why(&shown(&[under], &[], true), &flat), Some(COVERED));
        assert_eq!(why(&shown(&[under], &[], false), &flat), None);
        let out = [under[0], place([l + w + 200., t + h / 2.]), under[2]];
        assert_eq!(why(&shown(&[out], &[], true), &flat), None);

        // Points are squares of five pixels, also where their centre is just outside of the picture.
        let point = |x: f64, text| why(&shown(&[], &[place([x, 300.])], text), &flat);
        assert_eq!((point(400., false), point(-1., false), point(-3., false)), (None, None, Some(OUTSIDE)));
        let centre = shown(&[], &[place([l + w / 2., t + h / 2.])], true);
        assert_eq!(why(&centre, &flat), Some(COVERED));
    }

    /// Each frame of a film is looked at, whatever was seen in the one before, and its number is that of the film.
    #[test]
    fn the_empty_frame_of_a_film_is_named() {
        let part = shown(&[[[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]]], &[], false);
        let lens = Projection::Perspective { fov_y_rad: 0.8 };
        let mut views = vec![from_above(5., lens); 5];
        let go = |views: &[ViewState], first| part.has_to_be_seen(views, first, &|| false);
        assert!(go(&views, Some(40)).is_ok());
        views[3].camera.target_m = [0., 0., 10.];
        let said = format!("{:?}", go(&views, Some(40)).unwrap_err());
        assert!(said.contains("nothing to show in frame 43: everything is outside"), "{said}");
        views[2].transparency = vec![fid_view::state::TransparencyEntry { entity: Uuid::from_u128(7), alpha: 0. }];
        let said = format!("{:?}", go(&views, Some(40)).unwrap_err());
        assert!(said.contains("in frame 42: the view hides everything"), "{said}");
        assert!(matches!(part.has_to_be_seen(&views, None, &|| true), Err(HandlerError::Cancelled)));
    }

    /// A flat square of `side * side` points, compared with itself.
    fn compared(side: usize) -> (Snapshot, Uuid) {
        square(side, None)
    }
    /// The square as nominal of another mesh.
    fn compared_with(side: usize, points: &[Point], faces: &[[u64; 3]]) -> (Snapshot, Uuid) {
        square(side, Some((points, faces)))
    }
    type Scan<'a> = (&'a [Point], &'a [[u64; 3]]);
    fn square(side: usize, scanned: Option<Scan>) -> (Snapshot, Uuid) {
        let at = |i: usize| i as f64 * 0.01 / (side - 1) as f64;
        let points: Vec<Point> = (0..side * side).map(|i| [at(i % side), at(i / side), 0.]).collect();
        let cells = (0..side - 1).flat_map(|y| (0..side - 1).map(move |x| (y * side + x) as u64));
        let faces: Vec<_> =
            cells.flat_map(|a| [[a, a + 1, a + 1 + side as u64], [a, a + 1 + side as u64, a + side as u64]]).collect();
        let sheet = |points: &[Point], faces: &[[u64; 3]]| {
            Element::Mesh(Box::new(Mesh::from_points(FrameRef::from_bytes([1; 16]), points, faces).unwrap()))
        };
        let mut project = fid_scan_cmd::Project::default();
        let [nominal, scan] = [1, 2].map(Uuid::from_u128);
        project.elements.insert(nominal, sheet(&points, &faces));
        let (points, faces) = scanned.unwrap_or((&points, &faces));
        project.elements.insert(scan, sheet(points, faces));
        let raw = format!(
            r#"{{"actual":"{scan}","nominal":"{nominal}","alignment":"none","method":"shortest","max_distance":0.001,"max_angle":1}}"#
        );
        project.invoke_mcp("compare_surface_cad", raw.as_bytes()).unwrap();
        let field = project.journal.last().unwrap().outputs[0].0;
        let catalogue = Catalogue::shipped(Resolution::FiveStepCvd).unwrap();
        let mut maps = spec::Maps::new(Uuid::from_u128(3), [field.to_string()].into(), catalogue);
        let map = include_str!("../../../fixtures/viz/devfield-10k/cmap-5bin.json");
        maps.set_colormap_json(&field.to_string(), map.as_bytes()).unwrap();
        let map = maps.get(&field.to_string()).unwrap().clone();
        (
            Snapshot {
                buried: BTreeMap::new(),
                project,
                color_maps: [(field, map)].into(),
                usual_maps: Default::default(),
                map_order: vec![field],
                unjudged: BTreeMap::new(),
                reversed: Default::default(),
                chunks: BTreeMap::new(),
                unread: BTreeMap::new(),
                called: BTreeMap::new(),
            },
            field,
        )
    }

    /// The colours and patterns of the triangles.
    fn look(scene: &Scene) -> Vec<([u32; 3], Paint)> {
        scene.meshes.iter().flat_map(|m| &m.triangles).map(|t| (t.colour.map(f32::to_bits), t.paint)).collect()
    }
    fn alone(id: Uuid, mesh: Mesh) -> fid_pick::Targets {
        BTreeMap::from([(id, Target::new(GeometryElement::Mesh(mesh), false).unwrap())])
    }
    const ORDERS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];

    /// Elements that were imported together have IDs that begin alike.
    #[test]
    fn alike_names_are_told_apart() {
        let id = |end: u128| Uuid::from_u128(0x0190_a3b2_0000_7000_8000_0000_0000_0000 + end);
        let pen = Pen::new().unwrap();
        let long = |end: &str| format!("{}{end}", "Housing of the front axle, left side ".repeat(2));
        let given = [
            (1, "Scan 1".to_owned()),
            (2, "Scan 1".into()),
            (3, long("A")),
            (4, long("B")),
            (5, "Hub".into()),
            (6, "Scan  1".into()),
        ];
        let names = told_apart(given.iter().map(|(i, n)| (id(*i), written(n, &pen, id(*i)))).collect());
        assert_eq!(names[..2], ["Scan 1 [00000001]", "Scan 1 [00000002]"]);
        assert_eq!(names[4], "Hub");
        let different: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(different.len(), 6, "{names:?}");
        assert_eq!(names[5], "Scan 1 [00000006]", "two spaces look like one");
        let same_end = told_apart(vec![(id(1), "A".into()), (id((1 << 40) + 1), "A".into())]);
        assert_ne!(same_end[0], same_end[1]);
    }

    /// Large triangles that begin behind the camera are seen all the same, and what is cut away is not.
    #[test]
    fn a_covered_part_is_noticed_however_large_its_triangles_are() {
        let at = |i: usize, j: usize| [-1.5 + i as f64, -8. + 4. * j as f64, 0.];
        let points: Vec<Point> = (0..12).map(|k| at(k % 4, k / 4)).collect();
        let cells = [0, 1, 2, 4, 5, 6];
        let faces: Vec<[u64; 3]> = cells.iter().flat_map(|a| [[*a, a + 1, a + 5], [*a, a + 5, a + 4]]).collect();
        let (state, field) = compared_with(3, &points, &faces);
        let view = default_view_state(1600, 900);
        let hints = |view: &ViewState| {
            let placed = Placed { pose: Rigid::IDENTITY, notes: vec![], record: V::Null };
            let mut subject = field_subject(field, true, None, &state, placed, &|| false).unwrap();
            subject.look_behind_panel(std::slice::from_ref(view)).unwrap();
            subject.hints.len()
        };
        let behind = |p: &Point| dot(sub(*p, view.camera.eye_m), sub(view.camera.target_m, view.camera.eye_m)) <= 0.;
        assert!(points.iter().any(behind) && !points.iter().all(behind));
        assert_eq!(hints(&view), 1);
        let mut empty = view.clone();
        empty.clips = vec![fid_view::state::ClipPlane { id: 1, normal: [0., 0., 1.], offset_m: 0.001 }];
        assert_eq!(hints(&empty), 0);
    }

    /// A plate of 1000 by 600 by 1 mm whose upper face is 0.4 mm too high from x = 600 mm on, against the
    /// right one, with a label on each face at one place. As a mesh or as its points alone.
    fn plate(cloud: bool) -> (Snapshot, Uuid) {
        let at = |i: usize, z: f64| [(i % 21) as f64 * 0.05, (i / 21) as f64 * 0.05, z];
        let faces = |first: usize| {
            let cells = (0..12).flat_map(move |y| (0..20).map(move |x| first + y * 21 + x));
            cells.flat_map(|a| [[a, a + 1, a + 22], [a, a + 22, a + 21]]).map(|t| t.map(|i| i as u64))
        };
        let high = |i: usize| if i % 21 >= 12 { 0.0014 } else { 0.001 };
        let points = |lift: bool| -> Vec<Point> {
            let top = (0..273).map(|i| at(i, if lift { high(i) } else { 0.001 }));
            (0..273).map(|i| at(i, 0.)).chain(top).collect()
        };
        let frame = FrameRef::from_bytes([1; 16]);
        // The lower face looks down.
        let faces: Vec<[u64; 3]> = faces(0).map(|[a, b, c]| [a, c, b]).chain(faces(273)).collect();
        let mesh = |points: &[Point]| Element::Mesh(Box::new(Mesh::from_points(frame, points, &faces).unwrap()));
        let mut project = fid_scan_cmd::Project::default();
        let [nominal, scan] = [1, 2].map(Uuid::from_u128);
        project.elements.insert(nominal, mesh(&points(false)));
        let scanned = points(true);
        let element = if cloud {
            let points = fid_geo_types::PointCloud::from_points(frame, &scanned).unwrap();
            Element::Cloud(Box::new(fid_scan_cmd::Cloud::new(points)))
        } else {
            mesh(&scanned)
        };
        project.elements.insert(scan, element);
        let raw = format!(
            r#"{{"actual":"{scan}","nominal":"{nominal}","alignment":"none","method":"shortest","max_distance":0.0005,"max_angle":1}}"#
        );
        project.invoke_mcp("compare_surface_cad", raw.as_bytes()).unwrap();
        let field = project.journal.last().unwrap().outputs[0].0;
        for z in ["0", "0.0014"] {
            let raw = format!(r#"{{"source":"{field}","at":[0.8,0.3,{z}],"snap":0.0004}}"#);
            project.invoke_mcp("compare_point_add_label", raw.as_bytes()).unwrap();
        }
        let catalogue = Catalogue::shipped(Resolution::FiveStepCvd).unwrap();
        let mut maps = spec::Maps::new(Uuid::from_u128(3), [field.to_string()].into(), catalogue);
        let map = include_str!("../../../fixtures/viz/devfield-10k/cmap-5bin.json");
        maps.set_colormap_json(&field.to_string(), map.as_bytes()).unwrap();
        let color_maps = [(field, maps.get(&field.to_string()).unwrap().clone())].into();
        (
            Snapshot {
                buried: BTreeMap::new(),
                project,
                color_maps,
                usual_maps: Default::default(),
                map_order: vec![field],
                unjudged: BTreeMap::new(),
                reversed: Default::default(),
                chunks: BTreeMap::new(),
                unread: BTreeMap::new(),
                called: BTreeMap::new(),
            },
            field,
        )
    }

    /// The lower label is behind a wall of 1 mm on a part of 1 m, in both projections. The points of a cloud
    /// hide nothing. `LOOK_DIR` keeps the pictures.
    #[test]
    #[ignore = "draws: needs a Vulkan adapter, run with --ignored"]
    fn labels_on_a_thin_plate_and_on_a_cloud() {
        let mut renderer = Renderer::new(true).unwrap();
        for (name, cloud, ortho) in [("plate", false, false), ("plate-ortho", false, true), ("cloud", true, false)] {
            let (state, field) = plate(cloud);
            let placed = Placed { pose: Rigid::IDENTITY, notes: vec![], record: V::Null };
            let mut subject =
                field_subject(field, true, Some(LabelSet::empty(Uuid::from_u128(1))), &state, placed, &|| false)
                    .unwrap();
            let size = [1600, 900];
            let mut view = default_view_state(size[0], size[1]);
            let points = subject.points();
            let sphere = BoundingSphere::from_points(&points).unwrap();
            (view.camera.eye_m, view.camera.target_m, view.camera.up) = ([0.5, 0.3, 1.], [0.5, 0.3, 0.], [0., 1., 0.]);
            if ortho {
                view.camera.projection = fid_view::state::Projection::Ortho { height_m: 1. };
                view.camera = fit_camera(&view.camera, sphere, view.viewport);
            } else {
                view.camera = fit_camera(&view.camera, sphere, view.viewport);
                let seen = [view.camera];
                let free = reserved(std::slice::from_ref(&subject), size).unwrap();
                framing::closer(&mut view.camera, &seen, &framing::Cloud::of(points.into_iter()), size, free);
            }
            subject.place_labels(&view, None).unwrap();
            subject.bind(&mut view).unwrap();
            subject.look_behind_panel(std::slice::from_ref(&view)).unwrap();
            // Only the parallel view was not framed beside the legend.
            assert_eq!(subject.hints.len(), usize::from(ortho), "{name}: {:?}", subject.hints);
            let V::Arr(labels) = &subject.about["labels"] else { panic!() };
            let mut said: Vec<_> = labels.iter().map(|l| format!("{l:?}")).collect();
            said.sort_by_key(|l| l.contains("0.4000"));
            assert_eq!(said.len(), 2);
            assert!(said[0].contains("0.0000") && said[1].contains("+0.4000"), "{name}: {said:?}");
            assert_eq!([0, 1].map(|i| said[i].contains("behind the surface")), [!cloud, false], "{name}: {said:?}");
            let over = subject.scene.meshes.len();
            subject.draw_legend(&view).unwrap();
            subject.enlarge_points(2);
            let format = Format {
                width: 1600,
                height: 900,
                background: Background::Solid(MAP_BACKGROUND),
                supersample: 2,
                look: Look::Measuring,
                hollows: &[],
                contact_shadow: false,
            };
            let still = shot::still(&mut renderer, &subject.scene, over, &view, format).unwrap();
            // Every point is as large as in the window: about five by five pixels.
            // Right of the legend.
            let part = still.rgba.chunks_exact(4).enumerate().filter(|(i, _)| i % 1600 > 700);
            let orange = part.filter(|(_, p)| p[..3] == [0xe1, 0x99, 0x56]).count();
            assert!(orange > 80 * 16, "{name}: {orange}");
            if let Ok(dir) = std::env::var("LOOK_DIR") {
                std::fs::write(format!("{dir}/{name}.png"), shot::png(&still).unwrap()).unwrap();
            }
        }
    }

    /// A corner beyond the scale, one within it and one without data, in every order: the window and a
    /// capture show the same field in the same colours, and both the corner that must be seen.
    #[test]
    fn a_capture_has_the_colours_of_the_window() {
        let mut seen = std::collections::BTreeSet::new();
        for order in ORDERS {
            // 0.8 mm is beyond the last edge of 0.5 mm, and nothing is found 5 mm away.
            let heights = order.map(|k| [0.0008, 0.0001, 0.005][k]);
            let corners = [[0.002, 0.002], [0.008, 0.002], [0.002, 0.008]];
            let points: Vec<Point> = corners.iter().zip(heights).map(|([x, y], z)| [*x, *y, z]).collect();
            let (state, field) = compared_with(3, &points, &[[0, 1, 2]]);
            let colours = views::interactive::colour::of(&state, &|| false).unwrap().colours;
            let scan = Uuid::from_u128(2);
            let classes: Vec<Class> = colours[&scan].iter().map(|s| s.class).collect();
            assert_eq!(classes, order.map(|k| [Class::Beyond, Class::Within, Class::NoData][k]));
            let Element::Mesh(mesh) = &state.project.elements[&scan] else { panic!() };
            let (window, _) = views::interactive::scene(&alone(scan, (**mesh).clone()), &colours).unwrap();
            let placed = Placed { pose: Rigid::IDENTITY, notes: vec![], record: V::Null };
            let shown =
                field_subject(field, true, None, &state, placed, &|| false).unwrap_or_else(|e| panic!("{:?}", e.0));
            assert_eq!(look(&shown.scene), look(&window), "{order:?}");
            assert_eq!(shown.scene.meshes[0].mode, window.meshes[0].mode);
            let (legend, _) = shown.legend.as_ref().unwrap();
            let worst = views::interactive::colour::rgb(legend.rows[0].colour).map(f32::to_bits);
            assert_eq!(look(&window), [(worst, Paint::Flat)], "{order:?}");
            assert_eq!((legend.facts.beyond, legend.facts.total, legend.no_data), (1, 3, 1));
            seen.insert(look(&window)[0].0);
        }
        assert_eq!(seen.len(), 1);
    }

    /// No command gives a field its tolerance limits yet. The function that both draw with has the rule
    /// already: outside the limits comes first, then beyond the scale, then no data.
    #[test]
    fn the_corner_outside_the_limits_comes_first_in_every_order() {
        let (state, field) = compared(3);
        let Some(Element::Field { field, .. }) = state.project.elements.get(&field) else { panic!() };
        let map = state.color_maps.values().next().unwrap();
        let bands = spec::to_band_set(map).unwrap();
        use fid_scan_cmp::{band::*, DevStatus};
        for order in ORDERS {
            // Outside the limits of 0.05 mm, though within the scale; beyond the scale, on the side that
            // has no limit; and no data.
            let values = order.map(|k| [0.0001, -0.0009, 0.][k]);
            let status = order.map(|k| [DevStatus::Valid, DevStatus::Valid, DevStatus::NoMatch][k]);
            let samples = ScalarField { digest: field.digest(), values: &values, status: &status, weights: None };
            let binned = surface_bin(samples, &bands, None, &false.into()).unwrap();
            let limits = Limits { lower: None, upper: Some(0.00005) };
            let catalogue = Catalogue::shipped(Resolution::FiveStepCvd).unwrap();
            let shades = shade_field(map, &catalogue, &binned, &values, limits).unwrap().samples;
            let points = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
            let mesh = Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &[[0, 1, 2]]).unwrap();
            let id = Uuid::from_u128(9);
            let first = |class| shades.iter().find(|s| s.class == class).copied().unwrap();
            let shown = |shades: &[Shade]| {
                let colours = BTreeMap::from([(id, shades.to_vec())]);
                look(&views::interactive::scene(&alone(id, mesh.clone()), &colours).unwrap().0)[0]
            };
            let is = |s: Shade, paint| (views::interactive::colour::rgb(s.colour).map(f32::to_bits), paint);
            assert_eq!(shown(&shades), is(first(Class::OutsideLimits), Paint::Outside), "{order:?}");
            // Without the first, the second.
            let within = first(Class::NoData);
            let rest: Vec<Shade> =
                shades.iter().map(|s| if s.class == Class::OutsideLimits { within } else { *s }).collect();
            assert_eq!(shown(&rest), is(first(Class::Beyond), Paint::Flat), "{order:?}");
        }
    }

    #[test]
    fn a_drawing_reads_the_scan_once_whatever_its_size() {
        for side in [3, 40] {
            let (state, field) = compared(side);
            let placed = Placed { pose: Rigid::IDENTITY, notes: vec![], record: V::Null };
            shape::READS.set(0);
            let shown =
                field_subject(field, true, None, &state, placed, &|| false).unwrap_or_else(|e| panic!("{:?}", e.0));
            assert_eq!(shape::READS.get(), 1, "{} points", side * side);
            assert_eq!(shown.scene.meshes[0].triangles.len(), 2 * (side - 1) * (side - 1));
        }
    }
}
