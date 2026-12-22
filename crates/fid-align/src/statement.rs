//! What an alignment says about itself to whoever uses it later (spec node `ALN.MODEL.ELEM`, *Statement*): its
//! state, whether the part fits in another way as well and who chose this one, how uncertain the pose is, and the
//! warnings of the runs behind it.
//!
//! Good distances do not tell a right place from a wrong one when a part fits in two ways. So this goes along from
//! the search to every fit that starts from it, also when the search is deleted later. It is read from what the
//! journal has recorded; nothing is added to an event, and a search of an earlier version has it as well.

use crate::{
    element::{id_value, obj},
    runs::PREALIGN_CMD,
    workspace::{optional, text, Fields, Workspace},
};
use fid_align_solve::pre_ambig::{DEFAULT_SCORE_REL_TOL, SCORE_ABS_FLOOR, SCORE_REL_FLOOR};
use fid_canon::CValue as V;
use fid_uuid::Uuid;

/// The part fits in another way about as well as in this one, so the distances alone do not show that it is right.
pub const FITS_ANOTHER_WAY: &str = "fits_another_way";

/// One run, kept when its alignment is deleted.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Past {
    /// The alignment it started from.
    start: Option<Uuid>,
    /// What the search found, for a search.
    search: Option<Search>,
    warnings: Vec<String>,
}

/// Another position that a search found.
#[derive(Debug, Clone, PartialEq)]
pub struct OtherPose {
    /// Its number in the list of the search: `candidate_index` takes it.
    pub rank: u64,
    /// Whether it fits about as well as the best one, by the rule of the search (ALN.PRE.AMBIG REQ-004).
    pub fits_as_well: bool,
    pub score: f64,
    pub trimmed_rms_m: f64,
    /// Where it puts the data in the root frame, `{r, t}`, as the search left it: not refined by a fit.
    pub root_transform: V,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Search {
    /// `unique`, `ambiguous` or `chosen_by_user`, the last with who it was.
    outcome: String,
    by: (String, &'static str),
    removed_by_hints: f64,
    taken: Option<OtherPose>,
    others: Vec<OtherPose>,
}

/// What is known of other poses. See [`Workspace::statement`].
#[derive(Debug, Clone, PartialEq)]
pub enum OtherPoses {
    /// A search over all positions is behind the alignment.
    Searched {
        /// The alignment of the search, which can be deleted since.
        search: Uuid,
        /// The others that it found, the best first; empty when there was none.
        others: Vec<OtherPose>,
    },
    /// Nobody looked: the fit began where somebody or something put the part.
    NotSearched,
    /// The project does not know how the alignment was made.
    NotStated,
}

impl Search {
    fn read(result: &Fields, by: (String, &'static str)) -> Option<Search> {
        let V::Arr(rows) = result.get("candidates")? else { return None };
        let num = |o: &Fields, k: &str| match o.get(k) {
            Some(V::Num(x)) if x.is_finite() => Some(*x),
            _ => None,
        };
        let pose = |v: &V| {
            let V::Obj(o) = v else { return None };
            Some(OtherPose {
                rank: num(o, "rank")? as u64,
                fits_as_well: false,
                score: num(o, "score")?,
                trimmed_rms_m: num(o, "trimmed_rms_m")?,
                root_transform: o.get("transform")?.clone(),
            })
        };
        let mut poses = rows.iter().map(pose).collect::<Option<Vec<_>>>()?;
        // The rule of the search itself, whose list begins with the best.
        let best = poses.first()?.score;
        let near = (DEFAULT_SCORE_REL_TOL.max(SCORE_REL_FLOOR) * best.abs()).max(SCORE_ABS_FLOOR);
        // The search compared the poses too, and found the best to be the only one.
        let alone = result.get("outcome") == Some(&text("unique"));
        poses.iter_mut().for_each(|p| p.fits_as_well = !alone && best - p.score <= near);
        let taken = match result.get("selected") {
            Some(V::Arr(a)) => match a.first() {
                Some(V::Num(x)) => *x as u64,
                _ => return None,
            },
            _ => return None,
        };
        let (mut mine, others): (Vec<_>, Vec<_>) = poses.into_iter().partition(|p| p.rank == taken);
        let record = result.get("record").and_then(|r| if let V::Obj(o) = r { Some(o) } else { None });
        let Some(V::Str(outcome)) = result.get("outcome") else { return None };
        Some(Search {
            outcome: outcome.clone(),
            by,
            removed_by_hints: record.and_then(|r| num(r, "removed_by_hints")).unwrap_or(0.0),
            taken: mine.pop(),
            others,
        })
    }
}

impl OtherPose {
    fn to_value(&self) -> V {
        obj([
            ("rank", V::Num(self.rank as f64)),
            ("fits_as_well", V::Bool(self.fits_as_well)),
            ("score", V::Num(self.score)),
            ("trimmed_rms_m", V::Num(self.trimmed_rms_m)),
            ("root_transform", self.root_transform.clone()),
        ])
    }
}

impl Workspace {
    /// Keeps what the run of `key` says about other poses, and its warnings.
    pub(crate) fn remember(&mut self, key: Uuid) {
        let Some((command, params, V::Obj(result))) = self.runs.get(&key) else { return };
        let Some(a) = self.model.get(&key) else { return };
        let warnings = match result.get("warnings") {
            Some(V::Arr(w)) => {
                w.iter().filter_map(|w| if let V::Str(s) = w { Some(s.clone()) } else { None }).collect()
            }
            _ => Vec::new(),
        };
        let by = (a.provenance().principal().to_string(), a.provenance().kind().as_str());
        let search = (command == PREALIGN_CMD).then(|| Search::read(result, by)).flatten();
        let start = optional(params.get("parent")).ok().flatten();
        self.past.insert(key, Past { start, search, warnings });
    }

    /// `key` and what it started from, from the last run back to the first.
    fn runs_behind(&self, key: Uuid) -> Vec<(Uuid, &Past)> {
        let (mut out, mut next) = (Vec::new(), Some(key));
        // A run can only name one that was there before it.
        while let Some((k, past)) = next.and_then(|k| Some((k, self.past.get(&k)?))) {
            if out.len() > self.past.len() {
                break;
            }
            out.push((k, past));
            // A search looks everywhere, so what it stood on has no part in what it found.
            next = past.start.filter(|_| past.search.is_none());
        }
        out
    }

    /// The alignments that say what the alignment or the frame `key` is worth: itself, or those a frame stands on.
    fn judged(&self, key: Uuid) -> Vec<Uuid> {
        if self.model.get(&key).is_some() || self.frame(key).is_none() {
            return vec![key];
        }
        self.behind_frame(key).into_iter().filter(|k| self.frame(*k).is_none()).collect()
    }

    /// Other positions in which the part fits, as far as anybody looked.
    pub fn other_poses(&self, key: Uuid) -> OtherPoses {
        let behind = self.runs_behind(key);
        match behind.iter().find_map(|(k, p)| Some((*k, p.search.as_ref()?))) {
            Some((search, found)) => OtherPoses::Searched { search, others: found.others.clone() },
            None if behind.is_empty() => OtherPoses::NotStated,
            None => OtherPoses::NotSearched,
        }
    }

    /// Whether the part is known to fit in another way about as well, for an alignment or a frame.
    pub fn fits_another_way(&self, key: Uuid) -> bool {
        self.judged(key).into_iter().any(|k| match self.other_poses(k) {
            OtherPoses::Searched { others, .. } => others.iter().any(|p| p.fits_as_well),
            _ => false,
        })
    }

    /// What `key` says about itself, for every reader: `{state, other_poses, uncertainty, warnings}`. What is not
    /// known is said to be so and never left out.
    pub fn statement(&self, key: Uuid) -> V {
        let behind = self.runs_behind(key);
        let found = behind.iter().find_map(|(k, p)| Some((*k, p.search.as_ref()?)));
        let other_poses = match (found, behind.is_empty()) {
            (Some((search, s)), _) => obj([
                ("state", text("searched")),
                ("search", id_value(&search)),
                ("outcome", text(&s.outcome)),
                ("chosen_by", obj([("principal", text(&s.by.0)), ("kind", text(s.by.1))])),
                ("removed_by_hints", V::Num(s.removed_by_hints)),
                ("taken", s.taken.as_ref().map_or(V::Null, OtherPose::to_value)),
                ("others", V::Arr(s.others.iter().map(OtherPose::to_value).collect())),
            ]),
            (None, true) => obj([("state", text("not_stated"))]),
            (None, false) => obj([("state", text("not_searched"))]),
        };
        let said = behind.iter().flat_map(|(k, p)| p.warnings.iter().map(move |w| (w.as_str(), *k)));
        let another =
            found.filter(|(_, s)| s.others.iter().any(|p| p.fits_as_well)).map(|(k, _)| (FITS_ANOTHER_WAY, k));
        let warning = |(code, by): (&str, Uuid)| {
            obj([
                ("code", text(code)),
                ("alignment", id_value(&by)),
                ("text", crate::words::warning(code).map_or(V::Null, text)),
            ])
        };
        obj([
            ("state", self.model.get(&key).map_or(V::Null, |a| text(a.status().as_str()))),
            ("other_poses", other_poses),
            // No method of this version states one, and the residuals of a fit are none.
            ("uncertainty", obj([("state", text("not_stated"))])),
            ("warnings", V::Arr(another.into_iter().chain(said).map(warning).collect())),
        ])
    }
}
