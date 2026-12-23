//! What every read says about whether a pose can be trusted, in the same words: `status`, `coarse` and
//! `poor_fit`. Also `align.list_frames@1` (spec node `ALN.MODEL.HIER.FRAME`), which shows where a frame came
//! from and what has become of that alignment.

use crate::{
    element::{id_value, obj, transform_value},
    hier::mirror_frame_id,
    runs::{COARSE_WARNING, POOR_FIT},
    workspace::{graph, invalid, text, Doubt, Fields, NamedFrame, Workspace, R},
    AlignmentStatus, ElementRef,
};
use fid_canon::CValue as V;
use fid_dep::ElementState;
use fid_geo_frame::FrameTree;
use fid_uuid::Uuid;

/// Registry command ID of the list of frames.
pub const LIST_FRAMES: &str = "align.list_frames@1";
/// The place comes from an alignment that is not `ok`.
pub const NOT_USABLE: &str = "alignment_not_usable";

/// The place comes from a 3-2-1 of version 1.0.0, whose origin can be wrong.
pub const OLD_321_ORIGIN: &str = "old_321_origin";
/// What [`OLD_321_ORIGIN`] means, for a person.
pub const OLD_321_ORIGIN_WORDS: &str =
    "The origin comes from a 3-2-1 alignment of version 1.0.0 (align.rps.classic@1.0.0). It is right for a plane, a line \
     and a point. With three planes, or with the axis of a cylinder, it depends on where the faces were probed and can be \
     centimetres off. Run `fid align run-321` again with the same elements, and use the new alignment";

/// The schema of the marks that a read of the project adds to an alignment's figures.
pub(crate) fn schema() -> [(&'static str, V); 5] {
    let flag = |why: &str| obj([("type", text("boolean")), ("description", text(why))]);
    let status = "The status of the alignment. Unless it is ok, the figures are not those of a finished fit.";
    [
        ("status", obj([("type", text("string")), ("description", text(status))])),
        ("coarse", flag("The place is a rough start only.")),
        ("poor_fit", flag("The scan does not lie on its reference as a scan of the part would.")),
        ("doubts", obj([
            ("type", text("array")),
            ("items", obj([("type", text("string"))])),
            ("description", text("What else is doubtful or good to know, by code, the warnings first. get-alignment says what each means, under warnings and notes.")),
        ])),
        (OLD_321_ORIGIN, obj([("type", text("string")), ("description", text("Only there when it applies: the origin of a 3-2-1 of version 1.0.0 can be wrong, and what to do."))])),
    ]
}

impl Workspace {
    /// `status`, `coarse` and `poor_fit` of an alignment or a frame.
    pub fn marks(&self, key: Uuid) -> Fields {
        let doubt = match self.model.get(&key) {
            Some(a) => Doubt {
                status: Some(a.status()),
                coarse: self.is_coarse(key),
                poor_fit: self.is_poor_fit(key),
                old_origin: self.has_old_origin(key),
            },
            None => self.frame_doubt(key),
        };
        let old = doubt.old_origin.then(|| (OLD_321_ORIGIN.to_string(), text(OLD_321_ORIGIN_WORDS)));
        let marks = [
            ("status".to_string(), text(doubt.status.unwrap_or(AlignmentStatus::Ok).as_str())),
            ("coarse".into(), V::Bool(doubt.coarse)),
            ("poor_fit".into(), V::Bool(doubt.poor_fit)),
            ("doubts".into(), V::Arr(self.carried(key).map(text).collect())),
        ];
        marks.into_iter().chain(old).collect()
    }

    /// The marks of the frame `key` and the warnings to show with its transform.
    pub fn frame_marks(&self, key: Uuid) -> Fields {
        let doubt = self.frame_doubt(key);
        let warnings = [
            (doubt.status.is_some(), NOT_USABLE),
            (doubt.coarse, COARSE_WARNING),
            (doubt.poor_fit, POOR_FIT),
            (self.fits_another_way(key), crate::FITS_ANOTHER_WAY),
            (doubt.old_origin, OLD_321_ORIGIN),
        ]
        .into_iter()
        .chain(
            crate::doubts::CARRIED
                .into_iter()
                .filter(|c| crate::doubts::goes_first(c))
                .map(|c| (self.has_doubt(key, c), c)),
        );
        let mut out = self.marks(key);
        out.insert("digest".into(), self.frame_digest(key).map_or(V::Null, |d| text(d.as_str())));
        out.insert("custody".into(), self.shown_custody(key));
        out.insert("warnings".into(), V::Arr(warnings.filter(|w| w.0).map(|w| text(w.1)).collect()));
        out
    }

    /// What has become of the place that `result` was evaluated in: `current` or `outdated`. This is the one
    /// answer for every read. A frame that was taken from an alignment does not depend on it in the project, so
    /// the state of the result alone does not tell when that alignment stops to hold.
    pub fn place_state(&self, result: Uuid) -> Option<&'static str> {
        let state = self.states.get(&result)?;
        let holds = |on: &Uuid| match self.model.get(on) {
            Some(a) => a.status() == AlignmentStatus::Ok,
            None => self.frame(*on).is_none() || self.frame_doubt(*on).status.is_none(),
        };
        let all = self.edges.inputs_of(&result).into_iter().flatten().all(holds);
        Some(if all && state == ElementState::Current { "current" } else { "outdated" })
    }

    /// The named frames by ID, `align.list_frames@1`.
    pub fn list_frames(&self, params: &V) -> R<V> {
        if !matches!(params, V::Obj(p) if p.is_empty()) {
            return Err(invalid());
        }
        let tree = self.tree()?;
        let rows = self.frames().map(|(key, f)| self.frame_row(&tree, *key, f)).collect::<R<_>>()?;
        Ok(obj([("frames", V::Arr(rows))]))
    }

    fn frame_row(&self, tree: &FrameTree, key: Uuid, f: &NamedFrame) -> R<V> {
        let root = tree.resolve(mirror_frame_id(key), tree.world()).map_err(graph)?;
        let parent = f.frame.parent.filter(|p| *p != tree.world()).map(|p| Uuid::from_bytes(p.to_bytes()));
        let state = f.source.as_ref().map(|s| match self.model.get(&s.id) {
            None => "deleted",
            // Also when a parent of it has moved.
            Some(_) if !self.lineage.has_taken(key, &self.contents_of(s.id)) => "changed",
            Some(_) => "current",
        });
        let mut row = self.frame_marks(key);
        row.extend([
            ("id".to_string(), id_value(&key)),
            ("name".into(), text(&f.frame.name)),
            ("parent".into(), parent.as_ref().map_or(V::Null, id_value)),
            ("root_transform".into(), transform_value(&root)),
            ("source".into(), f.source.as_ref().map_or(V::Null, ElementRef::to_value)),
            ("source_state".into(), state.map_or(V::Null, text)),
        ]);
        Ok(V::Obj(row))
    }
}
