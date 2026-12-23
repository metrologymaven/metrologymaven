//! What an alignment says about itself to whoever uses it later (spec node `ALN.MODEL.ELEM`, *Statement*): its
//! state, whether the part fits in another way as well and who chose this one, how uncertain the pose is, and the
//! warnings of the runs behind it.
//!
//! Good distances do not tell a right place from a wrong one when a part fits in two ways. So this goes along from
//! the search to every fit that starts from it, also when the search is deleted later. It is read from what the
//! journal has recorded; nothing is added to an event, and a search of an earlier version has it as well.

use crate::{
    doubts,
    element::{id_value, obj},
    rps_run::{ITERATIVE, VECTOR},
    runs::{self, PREALIGN_CMD},
    runs::{BESTFIT_CMD, COARSE_WARNING, ELEMENTS_CMD, FEATURES_CMD, POOR_FIT},
    workspace::{optional, text, vector, Fields, Workspace},
};
use fid_align_solve::pre_ambig::{
    DEFAULT_POSE_ROTATION_TOL, DEFAULT_POSE_TRANSLATION_TOL, DEFAULT_SCORE_REL_TOL, SCORE_ABS_FLOOR, SCORE_REL_FLOOR,
};
use fid_canon::CValue as V;
use fid_uuid::Uuid;
use std::collections::{BTreeSet, VecDeque};

/// The part fits in another way about as well as in this one, so the distances alone do not show that it is right.
pub const FITS_ANOTHER_WAY: &str = "fits_another_way";

/// What `not_searched` means and what to do about it.
pub const NOBODY_LOOKED: &str =
    "Nobody looked whether the part also fits in another way. `fid align run-prealign` does, \
                                 with a mesh as the reference; a best-fit with that alignment as its `--parent` takes \
                                 over what it finds";

/// What `tried` means.
pub const TRIED: &str =
    "The fit tried turns and moves of the part and names what fits as well or better among its warnings and notes. That is \
     no search from any position: `fid align run-prealign` is one";

/// One run, kept when its alignment is deleted.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Past {
    /// The alignments that have a part in where it is: the one a fit started from, one whose place it kept or was
    /// given on top of, and those it was put below later. For a frame what it was taken from and what it hangs on.
    follows: Vec<Uuid>,
    /// Those it was put below later and that its place contains for good, because they were deleted since.
    placed: Vec<Uuid>,
    /// The one it was put below later and still hangs on.
    below: Option<Uuid>,
    /// Some of its place is that of what it follows: a lock, a direction that nothing fixes, a given matrix.
    keeps: bool,
    /// What the search found, for a search. `Some(None)` when its list is not known any more.
    search: Option<Option<Search>>,
    warnings: Vec<String>,
    /// The doubts, when the run was judged.
    doubts: Option<Vec<V>>,
    /// A best-fit or a search that has none, because its version did not look.
    unjudged: bool,
    /// The scan and the reference of a best-fit or a search.
    on: Option<[Uuid; 2]>,
    /// A best-fit of a version that tries other places.
    places: bool,
    /// See [`Workspace::has_old_origin`], as it was when this was last placed.
    old_origin: bool,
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
    /// A best-fit tried other places of the part and names those that fit as well among its doubts.
    Tried,
    /// Nobody looked: the fit began where somebody or something put the part.
    NotSearched,
    /// The project does not know how the alignment was made.
    NotStated,
}

impl Past {
    /// All that has a part in where it is.
    fn all(&self) -> impl Iterator<Item = &Uuid> {
        self.follows.iter().chain(&self.placed).chain(&self.below)
    }
    /// Whether it is a search that found another way, one in which the reference does not look the same.
    fn another(&self) -> bool {
        let same = self.doubts.iter().flatten().any(|d| doubts::code(d) == doubts::SYMMETRIC);
        !same && self.search.as_ref().is_some_and(|s| s.as_ref().is_some_and(Search::another))
    }
    /// Whether it looked for other places: a search, or a best-fit that says nothing else.
    fn tried(&self) -> bool {
        let again = |d: &V| matches!(d, V::Obj(o) if o.contains_key("solved_again"));
        let is = |d: &V| doubts::code(d) == doubts::NOT_TRIED || again(d);
        self.search.is_some() || self.places && !self.doubts.iter().flatten().any(is)
    }
    /// Whether the doubt `code` of what it follows does not hold for it.
    fn clears(&self, code: &str) -> bool {
        let Some(own) = self.doubts.as_ref().filter(|_| self.search.is_none()) else { return false };
        let checked = !own.iter().any(|d| [doubts::NOT_CHECKED, doubts::FEW_DIRECTIONS].contains(&doubts::code(d)));
        match code {
            POOR_FIT | doubts::NOT_CHECKED => checked,
            doubts::COVERS_PART | FITS_ANOTHER_WAY | doubts::SYMMETRIC => false,
            // A fit from there begins where the program has put the scan, and finds nothing better.
            doubts::MOVED => false,
            // A fit that found all of its place itself does not hang on them any more.
            // Only one that looked itself knows that no other place is better.
            doubts::BETTER_PLACE | doubts::NOT_JUDGED => checked && !self.keeps && self.tried(),
            _ => checked && !self.keeps,
        }
    }
}

impl Search {
    fn another(&self) -> bool {
        self.others.iter().any(|p| p.fits_as_well)
    }

    /// Who chose the pose. Nobody did where the search found one only, or left it open.
    fn chosen_by(&self) -> V {
        if self.outcome != "chosen_by_user" {
            return V::Null;
        }
        obj([("principal", text(&self.by.0)), ("kind", text(self.by.1))])
    }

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
        let first = poses.first()?.root_transform.clone();
        let listed = |v: Option<&V>| match v {
            Some(V::Arr(a)) => {
                a.iter().filter_map(|x| if let V::Num(x) = x { Some(*x as u64) } else { None }).collect()
            }
            _ => Vec::new(),
        };
        let near = (DEFAULT_SCORE_REL_TOL.max(SCORE_REL_FLOOR) * best.abs()).max(SCORE_ABS_FLOOR);
        // The search has decided it by score and pose, and says which ones: unless the caller chose, when it names that
        // one only. Then the rule is applied here.
        let selected = listed(result.get("selected"));
        let chosen = result.get("outcome") == Some(&text("chosen_by_user"));
        for p in &mut poses {
            let alike = || best - p.score <= near && (p.rank == 0 || differs(&first, &p.root_transform));
            p.fits_as_well = if chosen { alike() } else { selected.contains(&p.rank) };
        }
        let taken = *selected.first()?;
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

/// Whether two poses `{r, t}` differ by more than the tolerances of the search.
fn differs(a: &V, b: &V) -> bool {
    let read = |v: &V| {
        let V::Obj(o) = v else { return None };
        let V::Arr(r) = o.get("r")? else { return None };
        let [x, y, z] = &r[..] else { return None };
        let [x, y, z] = [x, y, z].map(|v| vector(v).ok());
        Some(([x?, y?, z?], vector(o.get("t")?).ok()?))
    };
    let (Some((ra, ta)), Some((rb, tb))) = (read(a), read(b)) else { return true };
    let trace: f64 = ra.iter().flatten().zip(rb.iter().flatten()).map(|(x, y)| x * y).sum();
    let far = ta.iter().zip(tb).any(|(x, y)| (x - y).abs() > DEFAULT_POSE_TRANSLATION_TOL);
    // The trace is 1 + 2 cos of the angle between them, and 1 - x^2 / 2 is below cos x.
    let tol = DEFAULT_POSE_ROTATION_TOL;
    far || trace < 3.0 - tol * tol
}

fn not_searched() -> V {
    obj([("state", text("not_searched")), ("text", text(NOBODY_LOOKED))])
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
        let search = (command == PREALIGN_CMD).then(|| Search::read(result, by));
        let parent = optional(params.get("parent")).ok().flatten();
        // For the others the parent is only what the place is written in.
        let starts = [BESTFIT_CMD, FEATURES_CMD, ELEMENTS_CMD, ITERATIVE, VECTOR].contains(&command.as_str());
        let follows = parent.filter(|_| search.is_none() && (starts || self.keeps_its_parent(key)));
        // When it runs again, what moved it since still has a part in its place.
        let follows = self.past.get(&key).map_or_else(|| follows.into_iter().collect(), |p| p.follows.clone());
        let old_origin = self.has_old_origin(key);
        let (placed, below) = self.past.get(&key).map_or_else(Default::default, |p| (p.placed.clone(), p.below));
        let (keeps, doubts) = (self.keeps_its_parent(key), self.judged.get(&key).cloned());
        let unjudged = doubts.is_none() && [BESTFIT_CMD, PREALIGN_CMD].contains(&command.as_str());
        // A best-fit of 1.1.0 can have doubts, and did not look for other places.
        let old = command == BESTFIT_CMD && !runs::looks_around(&a.algorithm().to_string());
        let unjudged = unjudged || old;
        let named = |k: &str| optional(params.get(k)).ok().flatten();
        let on = named("measured").zip(named("reference")).map(|(a, b)| [a, b]);
        let places = command == BESTFIT_CMD && doubts.is_some() && runs::looks_around(&a.algorithm().to_string());
        self.past.insert(
            key,
            Past { follows, placed, below, keeps, search, warnings, doubts, unjudged, places, on, old_origin },
        );
    }

    /// The same for a frame that was taken from or hangs on `follows`.
    pub(crate) fn remember_frame(&mut self, key: Uuid, follows: impl IntoIterator<Item = Uuid>) {
        let follows: Vec<Uuid> = follows.into_iter().collect();
        let old_origin = follows.iter().any(|k| self.had_old_origin(*k));
        let past = Past {
            follows,
            placed: Vec::new(),
            below: None,
            keeps: true,
            search: None,
            warnings: Vec::new(),
            doubts: None,
            unjudged: false,
            places: false,
            on: None,
            old_origin,
        };
        self.past.insert(key, past);
    }

    /// `key` was put below another parent, which places it now.
    pub(crate) fn remember_move(&mut self, key: Uuid) {
        let parent = self.model.get(&key).and_then(|a| a.parent().map(|p| p.id));
        let below = parent.filter(|_| self.was_moved(key));
        let old = self.has_old_origin(key);
        if let Some(past) = self.past.get_mut(&key) {
            past.below = below;
            past.old_origin = old;
        }
    }

    /// What `key` hangs on is deleted, and `key` stays where it is.
    pub(crate) fn remember_lift(&mut self, key: Uuid) {
        if let Some(past) = self.past.get_mut(&key) {
            past.placed.extend(past.below.take());
        }
    }

    /// [`Workspace::has_old_origin`], also of an alignment or a frame that was deleted since.
    pub fn had_old_origin(&self, key: Uuid) -> bool {
        if self.model.get(&key).is_some() {
            return self.has_old_origin(key);
        }
        let frame = self.frame(key).is_some() && self.frame_doubt(key).old_origin;
        frame || self.past.get(&key).is_some_and(|p| p.old_origin)
    }

    /// `key` and all that has a part in where it is, from the last back to the first.
    fn runs_behind(&self, key: Uuid) -> Vec<(Uuid, &Past)> {
        let (mut out, mut next, mut seen) = (Vec::new(), VecDeque::from([key]), BTreeSet::new());
        while let Some(k) = next.pop_front() {
            if let Some(past) = self.past.get(&k).filter(|_| seen.insert(k)) {
                out.push((k, past));
                next.extend(past.all());
            }
        }
        out
    }

    /// Whether `key`, an alignment or a frame, has the doubt `code`: its own, or that of something it takes its place from.
    /// A best-fit that was judged and lies well clears a poor fit before it, whatever was locked, because the whole scan
    /// was looked at. One that is held well clears a weak one, unless a lock took that direction over from it.
    /// Nothing clears the others.
    pub fn has_doubt(&self, key: Uuid, code: &str) -> bool {
        // One that looked, or one behind it, is enough.
        if code == doubts::NOT_TRIED {
            let behind = self.runs_behind(key);
            let not = |d: &V| doubts::code(d) == doubts::NOT_TRIED;
            let said = behind.iter().filter(|(_, p)| p.doubts.iter().flatten().any(not));
            // But for the same scan and the same reference.
            return said.into_iter().any(|(_, p)| !behind.iter().any(|(_, q)| q.tried() && q.on == p.on));
        }
        let (mut next, mut seen) = (vec![key], BTreeSet::new());
        while let Some(k) = next.pop() {
            let Some(past) = self.past.get(&k).filter(|_| seen.insert(k)) else { continue };
            let own = past.doubts.iter().flatten().any(|d| doubts::code(d) == code);
            let own = own || past.unjudged && code == doubts::NOT_JUDGED;
            if own || past.warnings.iter().any(|w| w == code) {
                return true;
            }
            next.extend(past.placed.iter().chain(&past.below));
            if !past.clears(code) {
                next.extend(&past.follows);
            }
        }
        false
    }

    /// Whether a run among `behind` tried other places, and none that did not is left without one that did.
    fn tried_for(&self, behind: &[(Uuid, &Past)]) -> bool {
        let first = behind.first().is_some_and(|(k, _)| self.has_doubt(*k, doubts::NOT_TRIED));
        !first && behind.iter().any(|(_, p)| p.tried())
    }

    /// The notes on `key`, in words with their figures.
    pub fn notes(&self, key: Uuid) -> Vec<String> {
        doubts::CARRIED.iter().filter(|c| !doubts::goes_first(c)).filter_map(|c| self.said(key, c)).collect()
    }

    /// The doubt `code` of `key`, or of what is behind it, in words with its figures.
    pub fn said(&self, key: Uuid, code: &str) -> Option<String> {
        if !self.has_doubt(key, code) {
            return None;
        }
        let behind = self.runs_behind(key);
        if code == doubts::NOT_JUDGED {
            return Some(doubts::NOT_JUDGED_WORDS.to_string());
        }
        let mut all = behind.iter().flat_map(|(_, p)| p.doubts.iter().flatten());
        all.find(|d| doubts::code(d) == code).and_then(|d| if let V::Obj(d) = d { doubts::words(d) } else { None })
    }

    /// The search that says most about `behind`: one that found another way before others.
    fn search_in<'a>(behind: &[(Uuid, &'a Past)]) -> Option<(Uuid, Option<&'a Search>)> {
        let all = || behind.iter().filter(|(_, p)| p.search.is_some());
        let one = all().find(|(_, p)| p.another()).or_else(|| all().next());
        one.and_then(|(k, p)| Some((*k, p.search.as_ref()?.as_ref())))
    }

    /// Other positions in which the part fits, as far as anybody looked, for an alignment or a frame.
    pub fn other_poses(&self, key: Uuid) -> OtherPoses {
        let behind = self.runs_behind(key);
        match Self::search_in(&behind) {
            Some((search, Some(found))) => OtherPoses::Searched { search, others: found.others.clone() },
            Some((_, None)) => OtherPoses::NotStated,
            None if behind.is_empty() => OtherPoses::NotStated,
            None if self.tried_for(&behind) => OtherPoses::Tried,
            None => OtherPoses::NotSearched,
        }
    }

    /// Whether the part is known to fit in another way about as well, for an alignment or a frame.
    pub fn fits_another_way(&self, key: Uuid) -> bool {
        let searched = self.runs_behind(key).iter().any(|(_, p)| p.another());
        searched || self.has_doubt(key, FITS_ANOTHER_WAY)
    }

    /// Adds to the answer of a best-fit that nobody looked for other poses, where that is so.
    pub(crate) fn answer_other_poses(&self, key: Uuid, answer: &mut V) {
        if let (V::Obj(o), OtherPoses::NotSearched) = (answer, self.other_poses(key)) {
            o.insert("other_poses".into(), not_searched());
        }
    }

    /// What `key` says about itself, for every reader: `{state, other_poses, uncertainty, warnings, notes}`. What is not
    /// known is said to be so and never left out.
    pub fn statement(&self, key: Uuid) -> V {
        let behind = self.runs_behind(key);
        let found = Self::search_in(&behind);
        let other_poses = match (found, behind.is_empty()) {
            (Some((search, Some(s))), _) => obj([
                ("state", text("searched")),
                ("search", id_value(&search)),
                ("outcome", text(&s.outcome)),
                ("chosen_by", s.chosen_by()),
                ("removed_by_hints", V::Num(s.removed_by_hints)),
                ("taken", s.taken.as_ref().map_or(V::Null, OtherPose::to_value)),
                ("others", V::Arr(s.others.iter().map(OtherPose::to_value).collect())),
            ]),
            (Some((_, None)), _) | (None, true) => obj([("state", text("not_stated"))]),
            (None, false) if self.tried_for(&behind) => obj([("state", text("tried")), ("text", text(TRIED))]),
            (None, false) => not_searched(),
        };
        let old = self.has_old_origin(key).then_some((crate::OLD_321_ORIGIN, key));
        let said = behind.iter().flat_map(|(k, p)| p.warnings.iter().map(move |w| (w.as_str(), *k)));
        // A run that was judged says it there, with its figures.
        let judged = |k: &Uuid| self.past.get(k).and_then(|p| p.doubts.as_ref());
        let twice = |c: &str, k: &Uuid| judged(k).into_iter().flatten().any(|d| doubts::code(d) == c);
        let said = said.filter(|(code, k)| !twice(code, k));
        let said = said.filter(|(code, _)| *code != POOR_FIT || self.has_doubt(key, POOR_FIT));
        // The rough place of a search is behind a fit that has settled, and no more than that.
        let said = said.filter(|(code, _)| *code != COARSE_WARNING || self.is_coarse(key));
        let unjudged = behind.iter().filter(|(_, p)| p.unjudged).map(|(k, _)| (doubts::NOT_JUDGED, *k));
        let unjudged = unjudged.filter(|_| self.has_doubt(key, doubts::NOT_JUDGED));
        let another = behind.iter().find(|(_, p)| p.another()).map(|(k, _)| (FITS_ANOTHER_WAY, *k));
        let doubts = behind.iter().flat_map(|(k, p)| p.doubts.iter().flatten().map(move |d| (d, *k)));
        // A poor start that a better fit has left behind is no doubt any more.
        // What a search found says more than a try of some turns.
        let known = another.is_some();
        let doubts = doubts.filter(|(d, _)| !(known && doubts::code(d) == FITS_ANOTHER_WAY));
        let doubts = doubts.filter(|(d, _)| self.has_doubt(key, doubts::code(d))).filter_map(|(d, by)| {
            let V::Arr(mut one) = doubts::shown(std::slice::from_ref(d)) else { return None };
            let V::Obj(mut o) = one.pop()? else { return None };
            o.insert("alignment".into(), id_value(&by));
            Some(V::Obj(o))
        });
        let warning = |(code, by): (&str, Uuid)| {
            obj([
                ("code", text(code)),
                ("alignment", id_value(&by)),
                ("level", text(if doubts::is_note(code) { "note" } else { "warning" })),
                ("text", crate::words::warning(code).map_or(V::Null, text)),
            ])
        };
        // What to do something about comes first and alone; the rest is good to know.
        let all = another.into_iter().chain(old).chain(unjudged).chain(said).map(warning).chain(doubts);
        let (notes, warnings) = all.partition::<Vec<_>, _>(|w| doubts::is_note(doubts::code(w)));
        obj([
            ("state", self.model.get(&key).map_or(V::Null, |a| text(a.status().as_str()))),
            ("other_poses", other_poses),
            // No method of this version states one, and the residuals of a fit are none.
            ("uncertainty", obj([("state", text("not_stated"))])),
            ("warnings", V::Arr(warnings)),
            ("notes", V::Arr(notes)),
        ])
    }
}
