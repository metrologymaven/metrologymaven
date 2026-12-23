//! The scan comparisons of a project, as the facts that a report shows of each.

use super::left_out::{LeftOut, Why};
use super::omit::{Omissions, Shown};
use crate::capture::report::{Drawer, Picture, Pictures, Unpictured};
use crate::inspection::align::{Behind, Poses, IN_DOUBT};
use crate::interop::bad;
use fid_bus::error::BusError;
use fid_bus::handler::{HandlerCtx, HandlerError, StateView};
use fid_canon::CValue::{self, Arr, Obj, Str};
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_overlay::legend::Unjudged;
use fid_project::{Tree, Uuid};
use fid_scan_cmd::{Element, Record, POINT_RESULT};
use fid_scan_cmp::DeviationField;
use fid_view::draw::Point;
use std::collections::{BTreeMap, BTreeSet};

/// What is known, and what it is.
pub(super) type Facts = Vec<(String, Fact)>;

/// What a report says in a cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Fact {
    pub shown: String,
    /// The same for a program that calculates with it, where the shown text has a plus or groups of digits.
    pub number: Option<String>,
}
impl From<String> for Fact {
    fn from(shown: String) -> Self {
        Self { shown, number: None }
    }
}
impl Fact {
    /// A number of points, as `19 980`.
    fn count(n: u64) -> Self {
        let digits = n.to_string();
        let mut shown = String::new();
        for (i, digit) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                shown.push(' ');
            }
            shown.push(digit);
        }
        Self { number: Some(digits).filter(|digits| *digits != shown), shown }
    }

    /// A deviation, as `+0.2030 mm`. `None` stands for a comparison without a compared point.
    fn deviation(metres: Option<f64>) -> Result<Self, BusError> {
        let Some(metres) = metres else { return Ok(millimetres(None)?.into()) };
        let (shown, number) = (signed(metres)?, length(metres)?);
        Ok(Self { number: Some(number).filter(|number| *number != shown), shown })
    }
}

/// Millimetres to 0.1 µm with a plus or a minus. Nothing stands before a zero.
fn signed(metres: f64) -> Result<String, BusError> {
    let shown = length(metres)?;
    let plus = metres > 0. && shown.bytes().any(|b| (b'1'..=b'9').contains(&b));
    Ok(if plus { format!("+{shown}") } else { shown })
}

/// Millimetres to 0.1 µm. `None` stands for a comparison without a compared point.
pub(super) fn millimetres(metres: Option<f64>) -> Result<String, BusError> {
    metres.map_or_else(|| Ok("none, because no point was compared".to_owned()), length)
}

/// Millimetres to 0.1 µm.
pub(super) fn length(metres: f64) -> Result<String, BusError> {
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    let shown = format(metres, &spec).map_err(|_| bad("a deviation cannot be shown"))?;
    Ok(format!("{} mm", shown.value))
}

/// What keeps a comparison from being good as it is. The worst comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Open {
    Deleted,
    Outdated,
    /// The scan does not lie on the reference as one of the part would, or another place fits better.
    WrongPlace,
    /// Another place fits better, and the start was chosen or locked: either that is wrong or the part.
    OtherPlace,
    /// The fit went to a better place than its first one, and a fault of the part can be the reason.
    Moved,
    /// Its 3-2-1 is of a version that could put the origin elsewhere.
    OldOrigin,
    Unfollowed,
}

impl Open {
    const ALL: [Self; 7] = [
        Self::Deleted,
        Self::Outdated,
        Self::WrongPlace,
        Self::OtherPlace,
        Self::Moved,
        Self::OldOrigin,
        Self::Unfollowed,
    ];

    /// All that is open about a comparison in the alignment `id`. "identity" stands for none.
    fn of(id: &str, behind: Option<&Behind>) -> Vec<Self> {
        let Some(behind) = behind else {
            return if id == "identity" { vec![] } else { vec![Self::Unfollowed] };
        };
        let found = [
            (behind.deleted, Self::Deleted),
            (!behind.current && !behind.deleted, Self::Outdated),
            (behind.old_origin, Self::OldOrigin),
        ];
        found.into_iter().filter(|(is, _)| *is).map(|(_, open)| open).collect()
    }

    /// The sentence about the comparisons `numbers`.
    fn said(self, numbers: &[usize]) -> String {
        let of = numbers.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
        match (self, numbers.len() == 1) {
            (Self::Deleted, true) => {
                format!("The alignment of scan comparison {of} was deleted. Do not use the deviations; compare again.")
            }
            (Self::Deleted, false) => format!(
                "The alignments of scan comparisons {of} were deleted. Do not use the deviations; compare again."
            ),
            (Self::Outdated, true) => format!(
                "Scan comparison {of} is outdated: its alignment, or what went into it, has changed since. Do not \
                 use the deviations; compare again."
            ),
            (Self::Outdated, false) => format!(
                "Scan comparisons {of} are outdated: their alignments, or what went into them, have changed since. \
                 Do not use the deviations; compare again."
            ),
            (Self::WrongPlace, one) => format!(
                "Scan comparison{} {of} {} most likely made in a wrong place of the part: the alignment fits badly. \
                 Do not use the deviations; align and compare again.",
                if one { "" } else { "s" },
                if one { "was" } else { "were" },
            ),
            (Self::OtherPlace, one) => format!(
                "In scan comparison{} {of} the scan would fit better turned or moved. Either it lies or is locked in the wrong \
                 place, or the part is made differently: look at the largest deviations before you decide.",
                if one { "" } else { "s" },
            ),
            (Self::Moved, one) => format!(
                "For scan comparison{} {of} the program chose the place itself: the fit left the one where it settled \
                 first, because another fits better. If the part is made differently, on the wrong side for example, that \
                 hides it. Check that the scan lies the right way round.",
                if one { "" } else { "s" },
            ),
            (Self::OldOrigin, one) => format!(
                "The origin of {} of scan comparison{} {of} can be wrong by centimetres: an earlier version of the \
                 program calculated the 3-2-1. Run the 3-2-1 again and compare again.",
                if one { "the alignment" } else { "the alignments" },
                if one { "" } else { "s" },
            ),
            (Self::Unfollowed, true) => format!(
                "This project does not follow what became of the alignment of scan comparison {of}: it can have \
                 changed since."
            ),
            (Self::Unfollowed, false) => format!(
                "This project does not follow what became of the alignments of scan comparisons {of}: they can have \
                 changed since."
            ),
        }
    }
}

/// Measured points of a comparison that have no reference within the search distance. The worst place of the part can be
/// among them, and no deviation of the report shows it.
struct Far {
    /// The number of the comparison, counted from 1.
    of: usize,
    points: u64,
    /// The distance of the farthest, with "at least" where the distance of some is not known. `None` where that says no
    /// more than the search distance.
    farthest: Option<String>,
    searched: String,
}

impl Far {
    fn of(of: usize, points: &Unjudged) -> Result<Option<Self>, BusError> {
        if points.far == 0 {
            return Ok(None);
        }
        let searched = length(points.radius_m)?;
        let farthest = Some(points.least_m).filter(|m| *m > points.radius_m).map(length).transpose()?;
        let farthest = farthest.filter(|far| *far != searched).map(|far| match points.farthest_m {
            Some(_) => far,
            None => format!("at least {far}"),
        });
        Ok(Some(Self { of, points: points.far, farthest, searched }))
    }

    /// The sentence for the first page.
    fn said(&self) -> String {
        let Self { of, points, farthest, searched } = self;
        let [points_are, were, the_farthest] = match points {
            1 => ["point of scan comparison", "was", "it"],
            _ => ["points of scan comparison", "were", "the farthest"],
        };
        let away = farthest.as_ref().map_or_else(String::new, |far| format!(": {the_farthest} is {far} away"));
        format!(
            "{points} measured {points_are} {of} {were} not judged, because the reference is more than {searched} \
             away{away}. The deviations of this comparison do not show this. Compare again with a larger search distance."
        )
    }
}

/// The sentence for the first page about `points` of the comparison `of` for which no nearest point of the reference was
/// found. They are not too far away, or nobody knows it, so a larger search distance does not help.
fn unanswered(&(of, points): &(usize, usize)) -> String {
    let [points_are, were, them, they_are] = match points {
        1 => ["point of scan comparison", "was", "it", "it is"],
        _ => ["points of scan comparison", "were", "them", "they are"],
    };
    format!(
        "{points} measured {points_are} {of} {were} not judged, because no nearest point of the reference was found for \
         {them}. No deviation is known there, and {they_are} within no limits."
    )
}

/// The comparisons of a project.
#[derive(Default)]
pub(super) struct Comparisons {
    pub all: Vec<Facts>,
    /// What is open about them, each with the number of the comparison, counted from 1.
    pub open: Vec<(Open, usize)>,
    /// What the first page says of each in `all`.
    about: Vec<About>,
    /// Those with points that are too far away to be judged.
    far: Vec<Far>,
    /// Those with points that have no answer, and how many.
    unanswered: Vec<(usize, usize)>,
    /// All scans and models, and what was made from them.
    pub elements: BTreeSet<Uuid>,
    /// The names of the scans and models, also of those that nothing was made from.
    pub names: BTreeMap<Uuid, String>,
    /// What the project has of scans and the report does not show.
    pub left_out: Vec<LeftOut>,
    /// The numbers of the comparisons whose reference faces into what it encloses.
    pub reversed: Vec<usize>,
    /// The pictures of the comparisons in `all` by their place there, or why there are none. A comparison that has no
    /// compared point, or whose picture nobody wants, is not here.
    pub pictures: BTreeMap<usize, Result<Vec<Picture>, String>>,
    /// The comparisons and the places on scans that the report has, and those that somebody left out.
    pub results: [Vec<Shown>; 2],
    /// Results that cannot be read; each has a section of its own among `all`.
    pub unread: Vec<String>,
}

/// What the first page says of a comparison.
struct About {
    scan: String,
    reference: String,
    /// How the scan came to lie on the reference, as a line.
    alignment: String,
    /// When the scan was imported.
    imported: Option<String>,
    /// The highest and the lowest deviation with their places.
    largest: Option<String>,
    /// How many points are outside the limits, such as `28 of 31,204 points outside +0.15/-0.15 mm.` Nothing is said
    /// without limits, and no command gives a comparison any yet.
    outside: Option<String>,
}

impl Comparisons {
    /// More of them say nothing more on the first page.
    const FIRST: usize = 5;

    /// Which scans were compared with what.
    pub fn subject(&self) -> Vec<String> {
        let imported =
            |about: &About| about.imported.as_ref().map_or_else(String::new, |at| format!(", imported {at}"));
        if let [one] = self.about.as_slice() {
            let [scan, reference] = [&one.scan, &one.reference];
            let scan = format!("Scan: {scan}{}", imported(one));
            return vec![scan, format!("Reference: {reference}"), one.alignment.clone()];
        }
        let line = |(n, about): (usize, &About)| {
            let About { scan, reference, alignment, .. } = about;
            format!("Scan of comparison {}: {scan}{}. Reference: {reference}. {alignment}", n + 1, imported(about))
        };
        let lines = self.about.iter().enumerate().take(Self::FIRST).map(line);
        lines.chain(self.others()).collect()
    }

    fn others(&self) -> Option<String> {
        let more = self.about.len().checked_sub(Self::FIRST).filter(|n| *n > 0)?;
        let comparisons = if more == 1 { "comparison" } else { "comparisons" };
        Some(format!("{more} more scan {comparisons}: see below."))
    }

    /// The largest deviations and where they are.
    pub fn largest(&self) -> Vec<String> {
        let line = |(n, about): (usize, &About)| {
            let largest = about.largest.as_ref()?;
            let outside = about.outside.as_ref().map_or_else(String::new, |outside| format!(" {outside}"));
            let of = if self.about.len() == 1 { String::new() } else { format!("Scan comparison {}: ", n + 1) };
            Some(format!("{of}{largest}{outside}"))
        };
        let mut lines: Vec<String> = self.about.iter().enumerate().take(Self::FIRST).filter_map(line).collect();
        lines.extend(self.others());
        lines
    }

    /// What a person must know before looking at the numbers, the worst first.
    pub fn first(&self) -> Vec<String> {
        /// More names say nothing more.
        const NAMES: usize = 5;
        let named: Vec<String> = self.unread.iter().take(NAMES).cloned().collect();
        let more = self.unread.len().saturating_sub(NAMES);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        let missing = match self.unread.len() {
            0 => None,
            1 => Some("1 result of a scan command cannot be read and is not in this report".to_owned()),
            n => Some(format!("{n} results of scan commands cannot be read and are not in this report")),
        };
        let missing = missing.map(|what| format!("{what}: {}{more}.", named.join(", ")));
        let numbers =
            |open: Open| self.open.iter().filter(|(o, _)| *o == open).map(|(_, n)| *n).collect::<Vec<usize>>();
        let found = Open::ALL.into_iter().map(|open| (open, numbers(open)));
        let open = found.filter(|(_, numbers)| !numbers.is_empty()).map(|(open, numbers)| open.said(&numbers));
        let numbers = self.reversed.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
        let reversed = match self.reversed.len() {
            0 => None,
            1 => Some(format!("Signs of scan comparison {numbers} can be wrong: its reference faces inwards.")),
            _ => Some(format!("Signs of scan comparisons {numbers} can be wrong: their references face inwards.")),
        };
        let more = |all: usize| {
            let more = all.checked_sub(NAMES).filter(|n| *n > 0);
            more.map(|n| {
                let comparisons = if n == 1 { "comparison" } else { "comparisons" };
                format!("The same is true of points of {n} more scan {comparisons}.")
            })
        };
        let far = self.far.iter().take(NAMES).map(Far::said).chain(more(self.far.len()));
        let lost = self.unanswered.iter().take(NAMES).map(unanswered).chain(more(self.unanswered.len()));
        // The first one: a wrong sign makes every other sentence about that comparison worth less.
        reversed.into_iter().chain(missing).chain(open).chain(far).chain(lost).collect()
    }
}

/// A doubt that was recorded with a comparison, in words.
fn doubt(code: &str) -> String {
    match code {
        "coarse_alignment" => "It is only a rough one.".to_owned(),
        "poor_fit" => "The parts fit badly in it.".to_owned(),
        fid_align::doubts::BETTER_PLACE => "Turned or moved the scan would fit better.".to_owned(),
        fid_align::doubts::MOVED => "The fit left the place where it settled first.".to_owned(),
        fid_align::doubts::OTHER_UNIT => "The scan and the reference differ in size as two units do.".to_owned(),
        fid_align::doubts::NO_ANSWER => {
            "The reference has no answer for some of the points, which could change the position.".to_owned()
        }
        fid_align::doubts::LOCK_BESIDE => {
            "The points lie beside the place where a lock holds them: check the value that is locked.".to_owned()
        }
        fid_align::doubts::LOCK_UNSEEN => {
            "No point shows whether the value of its lock is right, because what would show it was not scanned."
                .to_owned()
        }
        fid_align::doubts::FACES_NOT_SCANNED => {
            "Some of the faces that were chosen for it have no points of the scan.".to_owned()
        }
        fid_align::doubts::FAR_POINTS => {
            "A group of points is far off: a defect, something that lies on the part, or a wrong place.".to_owned()
        }
        fid_align::doubts::NOT_JUDGED => format!("{}.", fid_align::doubts::NOT_JUDGED_WORDS),
        fid_align::doubts::NOT_CHECKED => {
            "The scan has too few points to tell whether it lies on the right faces of the part.".to_owned()
        }
        fid_align::doubts::CAN_SLIDE => {
            "The scan can move along the part and fit about as well, so its position that way is not determined."
                .to_owned()
        }
        fid_align::doubts::WEAKLY_HELD => {
            "The points hardly hold the part in one direction, so its position in that direction says little."
                .to_owned()
        }
        fid_align::doubts::UNSURE_ORIGIN => {
            "Its origin hangs on elements that hardly fix it, so it can be far from where it should be.".to_owned()
        }
        fid_align::doubts::UNSURE_DIRECTION => {
            "One of its elements could as well look the other way, which would turn the part round.".to_owned()
        }
        fid_align::doubts::PLACE_IGNORED => {
            "Its origin is beside one of its elements, which gives a direction only.".to_owned()
        }
        fid_align::doubts::COVERS_PART => {
            "The scan covers a small part of the reference, which can fit in several places.".to_owned()
        }
        fid_align::doubts::PART_NOT_SCANNED => {
            "Some of the reference has no points of the scan: it was not scanned, or is missing on the part.".to_owned()
        }
        fid_align::doubts::NOT_TRIED => {
            "Nobody tried whether the part also lies elsewhere, so a wrong place that fits well does not show."
                .to_owned()
        }
        fid_align::doubts::SYMMETRIC => {
            "The part looks the same in another place, so the scan cannot tell which way round it lies.".to_owned()
        }
        fid_align::doubts::FEW_POINTS => "Its position in one direction rests on few of the points.".to_owned(),
        fid_align::doubts::HELD_BY_LOCK => {
            "Only a lock holds the part in one direction, and no point of the scan does.".to_owned()
        }
        fid_align::doubts::FEW_DIRECTIONS => {
            "Too few of the points show which way the faces look, so only their distances speak for the place."
                .to_owned()
        }
        "fits_another_way" => {
            "The part fits in another way about as well, so good distances do not show that this one is right."
                .to_owned()
        }
        fid_align::OLD_321_ORIGIN => format!("{}.", fid_align::OLD_321_ORIGIN_WORDS),
        "actual_not_an_input" => "It was made from another scan.".to_owned(),
        IN_DOUBT => {
            "A feature that it was made from is in doubt: the value of that feature in the project says why.".to_owned()
        }
        "alignment_without_inputs" => {
            "It was made from numbers only, so nothing shows that it belongs to this scan.".to_owned()
        }
        other => format!("The project recorded a doubt about it that this version does not know: {other}."),
    }
}

/// The line of the first page about the alignment `id` of a comparison. What is doubtful about it stands further down.
fn aligned(id: &str, behind: Option<&Behind>) -> String {
    match behind {
        _ if id == "identity" => {
            "The scan was not aligned: its deviations are in the coordinates that it came in.".to_owned()
        }
        None => "Alignment: one that this project does not follow".to_owned(),
        Some(Behind { kind, recalled: Some(name), .. }) => format!("Alignment: {kind}, by the saved method \"{name}\""),
        Some(Behind { kind, .. }) => format!("Alignment: {kind}"),
    }
}

/// What a comparison says about the alignment `id` that it used, with the names of what that was made from and
/// the doubts recorded with the comparison. "identity" stands for none.
fn alignment(id: &str, behind: Option<&Behind>, from: &[String], doubts: &[String]) -> String {
    /// More names say nothing more.
    const NAMES: usize = 3;
    if id == "identity" {
        return "None. The scan was compared in the coordinates that it came in.".to_owned();
    }
    let Some(behind) = behind else {
        return format!(
            "{id}. This project does not follow what became of this alignment: it can have changed since, and this \
             report did not check how good it is."
        );
    };
    let mut said = String::new();
    if behind.deleted {
        said.push_str("DELETED: it is not in the project any more. ");
    } else if !behind.current {
        said.push_str("OUTDATED: it, or what went into it, has changed since this comparison. ");
    }
    said.push_str(&behind.kind);
    if !from.is_empty() {
        let more = from.len().checked_sub(NAMES).filter(|n| *n > 0).map(|n| format!("{n} more"));
        let names: Vec<String> = from.iter().take(NAMES).cloned().chain(more).collect();
        said.push_str(&format!(", made from {}", names.join(", ")));
    }
    if let Some(name) = &behind.recalled {
        said.push_str(&format!(", by the saved method \"{name}\""));
    }
    said.push_str(&format!(" ({id})."));
    let by = |(name, person): &(String, bool)| {
        format!("by \"{}\"{}", name, if *person { "" } else { ", an agent or a script" })
    };
    said.extend(behind.made_by.as_ref().map(|who| format!(" Made {}.", by(who))));
    said.extend(behind.changed_by.as_ref().map(|who| format!(" Last changed {}.", by(who))));
    // An older comparison did not record it.
    let more = (behind.in_doubt && !doubts.iter().any(|d| d == IN_DOUBT)).then_some(IN_DOUBT);
    for code in doubts.iter().map(String::as_str).chain(more) {
        said.push(' ');
        // With its figures, where the project has them still.
        said.push_str(&behind.said.get(code.as_str()).map_or_else(|| doubt(code), |text| format!("{text}.")));
    }
    if !behind.notes.is_empty() {
        said.push_str(&format!(" Good to know: {}.", behind.notes.join(". ")));
    }
    said.push_str(" This report did not check how good this alignment is.");
    said
}

/// The names of the elements of a project, as a report writes them.
struct Names<'a> {
    tree: &'a Tree,
    elements: &'a BTreeMap<Uuid, Element>,
    /// The names of the scans and models.
    of_scans: BTreeMap<Uuid, String>,
}

impl<'a> Names<'a> {
    /// `time` gives the time when an element was imported.
    fn new(
        tree: &'a Tree,
        elements: &'a BTreeMap<Uuid, Element>,
        view: &dyn StateView,
        time: &dyn Fn(&Uuid) -> Option<String>,
    ) -> Self {
        let renamed = |id: &Uuid| tree.element(id).is_some_and(fid_project::Element::is_renamed);
        let scans = elements.iter().filter(|(_, element)| matches!(kind(element), Some((Why::Scan, _))));
        // Of a mesh that no command has used only the project knows.
        let is_mesh = |id: &&Uuid| tree.element(id).is_some_and(|e| e.type_id() == crate::scan_mesh::MESH_TYPE);
        let ids: BTreeSet<Uuid> =
            scans.map(|(id, _)| *id).chain(tree.tree_order().iter().filter(is_mesh).copied()).collect();
        let files: BTreeMap<Uuid, String> = ids
            .iter()
            .filter_map(|id| Some((*id, file_name(&crate::scan::import_of(view, id)?.source.to_string()))))
            .collect();
        let all = ids.iter().map(|id| {
            let object = name(tree, id, elements.get(id));
            // What a person called it, or its file. The name of an object in a file is often the same in every file.
            let first = files.get(id).filter(|_| !renamed(id)).unwrap_or(&object).clone();
            (*id, (first, object))
        });
        Self { tree, elements, of_scans: told_apart(all.collect(), time) }
    }

    fn of(&self, id: &Uuid) -> String {
        let found = self.of_scans.get(id).cloned();
        found.unwrap_or_else(|| name(self.tree, id, self.elements.get(id)))
    }
}

/// The names of `all`, each with the name of its object. Behind a name that several have stands the first of these
/// that tells them apart: the object, the time of the import, the end of the ID. Never the folder: it can hold the name
/// of a customer or a person.
fn told_apart(all: BTreeMap<Uuid, (String, String)>, time: &dyn Fn(&Uuid) -> Option<String>) -> BTreeMap<Uuid, String> {
    let mut same: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
    for (id, (first, _)) in &all {
        same.entry(first).or_default().push(*id);
    }
    let mut out = BTreeMap::new();
    for (first, ids) in same {
        if let [id] = ids.as_slice() {
            out.insert(*id, first.to_owned());
            continue;
        }
        let object = |id: &Uuid| all.get(id).map(|(_, object)| object.clone()).filter(|object| object != first);
        let at = |id: &Uuid| time(id).map(|at| format!("imported {}", super::about::time(&at)));
        let ways: [Vec<Option<String>>; 2] = [ids.iter().map(object).collect(), ids.iter().map(at).collect()];
        let told = ways.into_iter().find_map(|way| {
            let told: Vec<String> = way.into_iter().collect::<Option<_>>()?;
            (told.iter().collect::<BTreeSet<_>>().len() == ids.len()).then_some(told)
        });
        let told = told.unwrap_or_else(|| {
            let end = |id| format!("ID ending {}", super::data::end_of(id, &ids));
            ids.iter().map(end).collect()
        });
        out.extend(ids.iter().zip(told).map(|(id, told)| (*id, format!("{first} ({told})"))));
    }
    out
}

/// The name of the file in `source`, the location that an import has, without its folder.
fn file_name(source: &str) -> String {
    source.rsplit(['/', '\\', ':']).next().unwrap_or(source).to_owned()
}

/// The name that a person gave the element. What was calculated has none: then what it is, with the start of
/// its ID to tell it from others.
fn name(tree: &Tree, id: &Uuid, element: Option<&Element>) -> String {
    let named = tree.element(id).map(|e| e.name().as_untrusted_str().trim()).filter(|name| !name.is_empty());
    if let Some(name) = named {
        return name.to_owned();
    }
    let what = match element {
        Some(Element::Cloud(_)) => "points calculated in this project",
        Some(Element::Mesh(_) | Element::DerivedMesh(_)) => "mesh calculated in this project",
        Some(Element::Cad { .. }) => "CAD model without a name",
        // None of these is the scan or the reference of a comparison.
        Some(
            Element::Field { .. }
            | Element::Alignment { .. }
            | Element::Section(_)
            | Element::SectionComparison { .. }
            | Element::Slice(_)
            | Element::Thickness { .. }
            | Element::Record(_)
            | Element::Region(_),
        ) => "element without a name",
        None if tree.element(id).is_some() => "element without a name",
        None => "not in the project any more",
    };
    let id = id.to_string();
    format!("{what} ({})", id.split('-').next().unwrap_or(&id))
}

/// Whether `element` is a scan or a model, and if it is not, what it is in words. None for what is no result: a
/// selection and a group say what somebody chose. A comparison and an alignment are named elsewhere.
fn kind(element: &Element) -> Option<(Why, &'static str)> {
    Some(match element {
        Element::Cloud(_) | Element::Mesh(_) | Element::DerivedMesh(_) | Element::Cad { .. } => (Why::Scan, ""),
        Element::Field { .. } | Element::Alignment { .. } | Element::Region(_) => return None,
        Element::SectionComparison { .. } => (Why::ScanResult, "section comparison"),
        Element::Thickness { .. } => (Why::ScanResult, "wall thickness"),
        Element::Section(_) => (Why::ScanDetail, "section"),
        Element::Slice(_) => (Why::ScanDetail, "slice"),
        Element::Record(record) => return kind_of_record(record.kind),
    })
}

/// The same of what a scan command read out of a scan or a comparison.
fn kind_of_record(kind: &str) -> Option<(Why, &'static str)> {
    Some(match kind {
        "cloud_group" => return None,
        POINT_RESULT => (Why::ScanResult, "comparison point"),
        "edge_comparison" => (Why::ScanResult, "edge comparison"),
        "slice_fit" => (Why::ScanResult, "fit to a slice"),
        // It compares the wall thickness with limits.
        "thickness_stats" => (Why::ScanResult, "statistics of a wall thickness"),
        "extremes" => (Why::ScanDetail, "largest deviations"),
        "label" => (Why::ScanDetail, "label"),
        _ => (Why::ScanDetail, "scan result of a kind that this version does not know"),
    })
}

/// Whether a member at any depth says that something is not between its limits, for a record of any kind: `inside` is
/// false, points are counted in `below` or `above`, or it is decided that it does not conform.
fn outside(value: &CValue) -> bool {
    match value {
        Obj(members) => members.iter().any(|(key, value)| match (key.as_str(), value) {
            ("inside", CValue::Bool(inside)) => !inside,
            ("below" | "above", CValue::Num(points)) => *points > 0.,
            ("decision" | "outcome", Str(decided)) => decided == "NONCONFORMS",
            (_, value) => outside(value),
        }),
        Arr(all) => all.iter().any(outside),
        _ => false,
    }
}

/// What a record says of the limits that something in it is outside of.
fn limits_broken(record: &Record) -> Result<Option<String>, BusError> {
    if !outside(&record.value) {
        return Ok(None);
    }
    let general = "outside its limits".to_owned();
    // The first region is the whole wall, and each other one a part of it.
    let (Some(Arr(limits)), Some(Arr(regions))) = (record.get("limits"), record.get("regions")) else {
        return Ok(Some(general));
    };
    let ([CValue::Num(min), CValue::Num(max)], Some(Obj(whole))) = (limits.as_slice(), regions.first()) else {
        return Ok(Some(general));
    };
    let mut said = vec![];
    for (side, limit) in [("below", min), ("above", max)] {
        if let Some(CValue::Num(points)) = whole.get(side).filter(|points| **points != CValue::Num(0.)) {
            let are = if *points == 1. { "point is" } else { "points are" };
            said.push(format!("{points} {are} {side} {}", length(*limit)?));
        }
    }
    Ok(Some(if said.is_empty() { general } else { format!("outside its limits: {}", said.join(" and ")) }))
}

/// What the report leaves out of an element that no comparison used.
fn unused(names: &Names<'_>, id: &Uuid, element: &Element) -> Result<Option<LeftOut>, BusError> {
    let Some((why, what)) = kind(element) else { return Ok(None) };
    if why == Why::Scan {
        return Ok(Some(LeftOut::new(why, names.of(id))));
    }
    let named = names.tree.element(id).map(|e| e.name().as_untrusted_str().trim()).filter(|name| !name.is_empty());
    let mut left = LeftOut::new(why, named.map_or_else(|| what.to_owned(), |name| format!("{what} {name}")));
    if let Element::Record(record) = element {
        left.bad = limits_broken(record)?;
        if let Some(Str(characteristic)) = record.get("char") {
            left.name = format!("{what} {characteristic}");
        }
    }
    Ok(Some(left))
}

/// In which stages the scans of the result `id` were measured.
enum MeasuredIn {
    Live(BTreeSet<Uuid>),
    /// One of them is in no stage any more but this removed one, by its label.
    Removed(Option<String>),
}

fn measured_in(view: &dyn StateView, tree: &Tree, id: &Uuid) -> MeasuredIn {
    let live = tree.live_stages();
    let mut found = BTreeSet::new();
    let removed = crate::scan::measured_from(view, *id).into_iter().find_map(|(scan, digest)| {
        let of: Vec<Uuid> = tree
            .element(&scan)?
            .slots()
            .iter()
            .filter(|(_, slot)| slot.digest == Some(digest))
            .map(|(stage, _)| *stage)
            .collect();
        let is_live = |stage: &&Uuid| live.contains(*stage);
        found.extend(of.iter().filter(is_live));
        let gone = of.first().filter(|_| !of.iter().any(|stage| is_live(&stage)))?;
        Some(super::data::label(tree, gone))
    });
    removed.map_or(MeasuredIn::Live(found), MeasuredIn::Removed)
}

/// The label of the removed stage in which the scan of the comparison `id` was measured, if it is in no other one.
fn removed(view: &dyn StateView, tree: &Tree, id: &Uuid) -> Option<Option<String>> {
    match measured_in(view, tree, id) {
        MeasuredIn::Live(_) => None,
        MeasuredIn::Removed(label) => Some(label),
    }
}

/// What the project knows about the alignment of a comparison.
#[derive(Default)]
struct Applied {
    behind: Option<Behind>,
    doubts: Vec<String>,
}

fn facts(
    actual: &Uuid,
    field: &DeviationField,
    names: &Names<'_>,
    applied: &Applied,
    pictures: Option<&Pictures>,
    places: Option<[Point; 2]>,
) -> Result<Facts, BusError> {
    let stats = field.stats().map_err(|_| bad("the deviations cannot be summed up"))?;
    let from = field.provenance();
    let reference = names.elements.iter().find(|(_, element)| element.digest() == from.nominal_digest);
    let reference = reference.map_or_else(|| "not in the project any more".to_owned(), |(id, _)| names.of(id));
    let made_from = applied.behind.iter().flat_map(|b| &b.from);
    let made_from: Vec<String> = made_from.map(|id| names.of(id)).collect();
    let lettered = |what: &str, letter: fn(&Pictures) -> &String| match pictures {
        Some(pictures) => format!("{what} ({})", letter(pictures)),
        None => what.to_owned(),
    };
    let (lowest, highest) =
        (lettered("Lowest deviation", |p| &p.lowest), lettered("Highest deviation", |p| &p.highest));
    let values: Vec<f64> = field.valid_indexes().filter_map(|i| field.values().get(i).copied()).collect();
    let rms = match values.len() {
        0 => None,
        n => Some(
            (fid_num::red::sum_sq(&values).map_err(|_| bad("the deviations cannot be summed up"))? / n as f64).sqrt(),
        ),
    };
    let alignment = alignment(&from.alignment_id, applied.behind.as_ref(), &made_from, &applied.doubts);
    // A lowest, highest or mean value of a part of the points says so itself, also where only that line is read.
    let of = |value: Option<f64>| -> Result<Fact, BusError> {
        let fact = Fact::deviation(value)?;
        if value.is_none() || stats.no_match == 0 {
            return Ok(fact);
        }
        let all = Fact::count(stats.valid + stats.no_match).shown;
        let part = format!(", of {} of {all} points; the others have no deviation", Fact::count(stats.valid).shown);
        Ok(Fact { shown: fact.shown + &part, number: fact.number.map(|number| number + &part) })
    };
    let mut what: Vec<(&str, Fact)> = vec![
        ("Scan", names.of(actual).into()),
        ("Reference", reference.into()),
        ("Alignment", alignment.into()),
        ("Points compared", Fact::count(stats.valid)),
        ("Points without a match", Fact::count(stats.no_match)),
        ("Points left out", Fact::count(stats.excluded)),
        (&lowest, of(stats.min)?),
        (&highest, of(stats.max)?),
        ("Mean deviation", of(stats.mean)?),
        ("RMS deviation", millimetres(rms)?.into()),
        ("Uncertainty", "not evaluated".to_owned().into()),
        ("Method", from.algorithm_id.to_string().into()),
        ("Search distance", millimetres(Some(from.max_distance_m))?.into()),
    ];
    // Said only where it is so, right below the points that they are among.
    let below = what.iter().position(|(what, _)| *what == "Points left out").unwrap_or(what.len());
    what.splice(below..below, unsure(field)?.into_iter().map(|(what, is)| (what, is.into())));
    // In the coordinates of the reference, right below each of the two.
    for (at, name) in places.into_iter().flatten().zip(["Highest deviation at", "Lowest deviation at"]) {
        let after = if name.starts_with("Highest") { &highest } else { &lowest };
        let row = what.iter().position(|(what, _)| *what == after.as_str()).map_or(what.len(), |row| row + 1);
        what.insert(row, (name, place(at)?.into()));
    }
    let mut facts: Facts = what.into_iter().map(|(what, is)| (what.to_owned(), is)).collect();
    // A table that stands alone, as in a CSV file, says which pictures belong to it.
    let all = pictures.into_iter().flat_map(|pictures| &pictures.all);
    facts.extend(all.map(|picture| ("SHA-256 of the picture".to_owned(), picture.digest.as_str().to_owned().into())));
    Ok(facts)
}

/// The sentence on the highest and the lowest deviation of a comparison, `None` without a compared point.
fn largest(
    field: &DeviationField,
    pictures: Option<&Pictures>,
    places: Option<[Point; 2]>,
) -> Result<Option<String>, BusError> {
    let stats = field.stats().map_err(|_| bad("the deviations cannot be summed up"))?;
    let (Some(max), Some(min)) = (stats.max, stats.min) else { return Ok(None) };
    let [high, low] = places.map_or([None; 2], |both| both.map(Some));
    let said = |value: f64, at: Option<Point>, letter: Option<&String>| {
        let at = at.map(place).transpose()?.map_or_else(String::new, |at| format!(" at {at}"));
        let letter = letter.map_or_else(String::new, |letter| format!(" ({letter})"));
        Ok::<_, BusError>(format!("{}{at}{letter}", signed(value)?))
    };
    let high = said(max, high, pictures.map(|p| &p.highest))?;
    let low = said(min, low, pictures.map(|p| &p.lowest))?;
    // The one that is farther from zero first.
    Ok(Some(match max.abs() < min.abs() {
        true => format!("Lowest deviation {low}, highest {high}."),
        false => format!("Highest deviation {high}, lowest {low}."),
    }))
}

/// In the coordinates of the reference.
fn place(at: Point) -> Result<String, BusError> {
    let [x, y, z] = at.map(length);
    Ok(format!("x {}, y {}, z {}", x?, y?, z?))
}

/// What a person must know of points without an answer, and of deviations that the reference itself makes uncertain.
fn unsure(field: &DeviationField) -> Result<Vec<(&'static str, String)>, BusError> {
    let mut out = Vec::new();
    let lost = field.not_judged().len();
    if lost > 0 {
        let said = format!(
            "{lost} of the points without a match. No nearest point of the reference was found for them, so no \
             deviation is known there, and they are within no limits."
        );
        out.push(("Points not judged", said));
    }
    if let Some(where_) = fid_scan_cmd::beyond_edge(field) {
        let said = format!("{} of the points without a match: {where_}", field.beyond_edge());
        out.push(("Points beside the reference", said));
    }
    let loose = field.at_loose_edges();
    if let Some(most) = loose.iter().map(|x| x.1).max_by(f64::total_cmp) {
        let said = format!(
            "{}, measured to edges of the reference that lie off their faces. They are uncertain by up to {}.",
            loose.len(),
            millimetres(Some(most))?
        );
        out.push(("Uncertain deviations", said));
    }
    Ok(out)
}

/// What the report of a run says of a scan.
type Remark<'a> = &'a dyn Fn(&Uuid) -> Option<String>;

/// Which results a report shows, and what the report of a run says of the scans in them.
pub(super) struct Wanted<'a> {
    /// `None` for all.
    pub only: Option<&'a BTreeSet<Uuid>>,
    pub remark: Remark<'a>,
    pub of_reference: Remark<'a>,
    pub omitted: &'a Omissions,
    /// Draws a picture of each comparison. One that cannot be drawn never stops the report.
    pub drawer: Option<Drawer<'a>>,
}

/// Every comparison at the head of `view`, in the order of their IDs, or those among `only`.
pub(super) fn read(
    host: &crate::scan::Host,
    poses: &Poses,
    view: &dyn StateView,
    ctx: &HandlerCtx,
    tree: &Tree,
    Wanted { only, remark, of_reference, omitted, mut drawer }: Wanted<'_>,
    points: &mut super::places::Points,
) -> Result<Comparisons, BusError> {
    let told = |e: HandlerError| match e {
        HandlerError::Refused(e) => e,
        _ => bad("the scans of the project cannot be read"),
    };
    let state = host.snapshot_for_some(view, ctx.cancel()).map_err(told)?;
    points.fill(&state.project, &crate::scan::points::created(view), only);
    let elements = &state.project.elements;
    let fields = || {
        let of_run = elements.iter().filter(|(id, _)| only.is_none_or(|only| only.contains(*id)));
        of_run.filter_map(|(id, element)| match element {
            Element::Field { actual, field } => Some((id, actual, field)),
            _ => None,
        })
    };
    let records = crate::scan::alignment_records(view);
    // The alignments are read only if a comparison used one.
    let mut behind = match fields().any(|(id, ..)| records.contains_key(id)) {
        true => poses.behind(view, ctx).map_err(told)?,
        false => BTreeMap::new(),
    };
    let mut out = Comparisons::default();
    let time = |id: &Uuid| super::import_time(host.store(), id).ok().flatten();
    let names = Names::new(tree, elements, view, &time);
    // Those that can be read in a picture.
    let mut labels = BTreeSet::new();
    for (id, actual, field) in fields() {
        // Its values are not in the report either. The stage of a run is never removed while it runs.
        if let Some(stage) = removed(view, tree, id).filter(|_| only.is_none()) {
            let scan = names.of(actual);
            out.left_out.push(LeftOut { stage, ..LeftOut::new(Why::RemovedComparison, scan) });
            continue;
        }
        let nominal = field.provenance().nominal_digest;
        let reference = elements.iter().find(|(_, element)| element.digest() == nominal).map(|(id, _)| id);
        let scan = names.of(actual);
        let from = reference.map_or_else(|| "a reference that is gone".to_owned(), |id| names.of(id));
        let result = Shown { id: *id, name: format!("deviations of {scan} from {from}"), also: Some(scan), bad: None };
        let out_of_it = omitted.has(id);
        out.results[usize::from(out_of_it)].push(result);
        if out_of_it {
            continue;
        }
        let doubts = match records.get(id) {
            Some(Obj(record)) => record.get("warnings").and_then(|w| if let Arr(w) = w { Some(w) } else { None }),
            _ => None,
        };
        let doubts = doubts.into_iter().flatten().filter_map(|w| if let Str(w) = w { Some(w.clone()) } else { None });
        let mut applied = Applied { behind: behind.remove(id), doubts: doubts.collect() };
        let old = fid_align::OLD_321_ORIGIN;
        if applied.behind.as_ref().is_some_and(|b| b.old_origin) && !applied.doubts.iter().any(|d| d == old) {
            applied.doubts.push(old.to_owned());
        }
        let drawn = drawer.as_mut().map(|drawer| drawer.of(*id, &names.of(actual), &state, view, ctx));
        let drawn = match drawn.transpose() {
            Ok(drawn) => drawn.flatten(),
            Err(Unpictured::Cancelled) => return Err(told(HandlerError::Cancelled)),
            Err(Unpictured::Because(why)) => {
                out.pictures.insert(out.all.len(), Err(why));
                None
            }
        };
        // A picture says the reason if they are not known.
        let places = match crate::capture::report::places(*id, &state, poses, view, ctx) {
            Ok(places) => places,
            Err(Unpictured::Cancelled) => return Err(told(HandlerError::Cancelled)),
            Err(Unpictured::Because(_)) => None,
        };
        let mut said = facts(actual, field, &names, &applied, drawn.as_ref(), places)?;
        out.about.push(About {
            reference: reference.map_or_else(|| "not in the project any more".to_owned(), |id| names.of(id)),
            alignment: aligned(&field.provenance().alignment_id, applied.behind.as_ref()),
            imported: time(actual).map(|at| super::about::time(&at)),
            largest: largest(field, drawn.as_ref(), places)?,
            outside: None,
            scan: names.of(actual),
        });
        if let Some(drawn) = drawn {
            labels.extend(drawn.labels);
            out.pictures.insert(out.all.len(), Ok(drawn.all));
        }
        // Right below the name of the scan, before any number.
        if let Some(what) = remark(actual) {
            said.insert(said.len().min(1), ("Remark on the scan".to_owned(), what.into()));
        }
        if let Some(what) = reference.and_then(of_reference) {
            let at = said.iter().position(|(what, _)| what == "Reference").map_or(said.len(), |at| at + 1);
            said.insert(at, ("Remark on the reference".to_owned(), what.into()));
        }
        if let Some(sentence) = state.reversed.get(id) {
            let at = said.iter().position(|(what, _)| what == "Reference").map_or(said.len(), |at| at + 1);
            said.insert(at, ("Signs in doubt".to_owned(), format!("{sentence}.").into()));
            out.reversed.push(out.all.len() + 1);
        }
        out.all.push(said);
        let open = Open::of(&field.provenance().alignment_id, applied.behind.as_ref());
        let has = |codes: &[&str]| applied.doubts.iter().any(|d| codes.contains(&d.as_str()));
        let found = [
            (has(&[fid_align::runs::POOR_FIT]), Open::WrongPlace),
            (has(&[fid_align::doubts::BETTER_PLACE, fid_align::doubts::LOCK_BESIDE]), Open::OtherPlace),
            (has(&[fid_align::doubts::MOVED]), Open::Moved),
        ];
        let found = found.into_iter().filter(|(is, _)| *is).map(|(_, open)| open);
        out.open.extend(open.into_iter().chain(found).map(|open| (open, out.all.len())));
        if let Some(points) = state.unjudged.get(id) {
            out.far.extend(Far::of(out.all.len(), points)?);
        }
        let lost = field.not_judged().len();
        out.unanswered.extend((lost > 0).then_some((out.all.len(), lost)));
    }
    let places = points.ids();
    // A run has one stage.
    if only.is_none() {
        let mut stages = BTreeMap::new();
        for id in &places {
            match measured_in(view, tree, id) {
                MeasuredIn::Removed(stage) => out.left_out.extend(points.leave_out(id, stage)),
                MeasuredIn::Live(of) => {
                    let labels = of.iter().filter_map(|stage| super::data::label(tree, stage));
                    stages.insert(*id, labels.collect::<Vec<_>>().join(", "));
                }
            }
        }
        // A project with one stage has nothing to tell apart.
        points.stages = (tree.live_stages().len() > 1).then_some(stages);
    }
    let [shown, omitted_now] = &mut out.results;
    omitted_now.extend(points.omit(omitted));
    shown.extend(points.shown());
    let references: BTreeSet<_> = fields().map(|(.., field)| field.provenance().nominal_digest).collect();
    let used = elements.iter().filter(|(_, element)| references.contains(&element.digest())).map(|(id, _)| *id);
    // What a scan was made from is behind the comparison too.
    let used = used.chain(fields().map(|(_, actual, _)| *actual)).chain(places);
    let mut used = crate::scan::with_sources(view, used.collect());
    used.extend(crate::scan::points::nominals(view, &used));
    let used = crate::scan::with_sources(view, used);
    let mut not_shown = vec![];
    for (id, element) in elements {
        if matches!(element, Element::Field { .. } | Element::Alignment { .. }) {
            continue;
        }
        out.elements.insert(*id);
        if only.is_some_and(|only| !only.contains(id)) {
            continue;
        }
        if !used.contains(id) && !labels.contains(id) {
            not_shown.extend(unused(&names, id, element)?);
        }
    }
    // Their IDs have no order that a person sees.
    not_shown.sort_by_cached_key(|left| super::data::natural(&left.name));
    out.left_out.extend(not_shown);
    out.names = names.of_scans;
    // What could not be read is named, so that nobody takes the report for complete.
    for (id, why) in state.unread.iter().filter(|(id, _)| only.is_none_or(|only| only.contains(*id))) {
        crate::observe::cannot_read(why);
        // A place by the name that a person gave it.
        let name = state.called.get(id).cloned().unwrap_or_else(|| id.to_string());
        out.unread.push(name.clone());
        out.elements.insert(*id);
        let result = ("Result".to_owned(), name.into());
        out.all.push(vec![result, ("Not shown".to_owned(), format!("{why}.").into())]);
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const ID: &str = "019a9a9b-0004-7001-8000-000000000001";

    /// An alignment that nobody checked is named, and the report says that it was not checked.
    #[test]
    fn a_comparison_names_its_alignment_and_that_nobody_checked_it() {
        let shown = alignment(ID, None, &[], &[]);
        assert!(shown.starts_with(ID) && shown.contains("can have changed since"), "{shown}");
        assert!(shown.ends_with("this report did not check how good it is."), "{shown}");
        assert!(alignment("identity", None, &[], &[]).starts_with("None. "));

        let behind = |current, agent: bool| Behind {
            kind: "Best fit".to_owned(),
            recalled: Some("fixture 7".to_owned()),
            from: vec![],
            made_by: Some((if agent { "bot 1" } else { "qa-1" }.to_owned(), !agent)),
            changed_by: agent.then(|| ("qa-1".to_owned(), true)),
            current,
            deleted: false,
            in_doubt: false,
            old_origin: false,
            notes: vec![],
            said: BTreeMap::new(),
        };
        let from = ["scan", "a", "b", "c", "d"].map(str::to_owned);
        assert_eq!(
            alignment(ID, Some(&behind(true, false)), &from, &[]),
            format!(
                "Best fit, made from scan, a, b, 2 more, by the saved method \"fixture 7\" ({ID}). Made by \"qa-1\". \
                 This report did not check how good this alignment is."
            )
        );
        // Notes come last, and the place that a fit has left is named with its figures.
        let notes = ["Moved by 4.0 mm", "The part looks the same"].map(str::to_owned).to_vec();
        let shown = alignment(ID, Some(&Behind { notes, ..behind(true, false) }), &[], &["poor_fit".to_owned()]);
        let end = "fit badly in it. Good to know: Moved by 4.0 mm. The part looks the same. This report did not check how good this alignment is.";
        assert!(shown.ends_with(end), "{shown}");
        let codes = ["coarse_alignment", "poor_fit", "actual_not_an_input", "alignment_without_inputs", "new_doubt"];
        let shown = alignment(ID, Some(&behind(false, true)), &from[..1], &codes.map(str::to_owned));
        assert!(shown.starts_with("OUTDATED: "), "{shown}");
        let who = "Made by \"bot 1\", an agent or a script. Last changed by \"qa-1\". ";
        for said in [who, "a rough one", "fit badly", "another scan", "numbers only", "know: new_doubt"] {
            assert!(shown.contains(said), "{said}: {shown}");
        }
    }

    #[test]
    fn a_deviation_has_a_sign_and_a_large_number_has_groups() {
        for (metres, shown, number) in [
            (0.000203, "+0.2030 mm", Some("0.2030 mm")),
            (-0.000297, "-0.2970 mm", None),
            (0., "0.0000 mm", None),
            (1e-9, "0.0000 mm", None),
        ] {
            let fact = Fact::deviation(Some(metres)).unwrap();
            assert_eq!((fact.shown.as_str(), fact.number.as_deref()), (shown, number));
        }
        for (n, shown, number) in
            [(999, "999", None), (19_980, "19 980", Some("19980")), (1_234_567, "1 234 567", Some("1234567"))]
        {
            let fact = Fact::count(n);
            assert_eq!((fact.shown.as_str(), fact.number.as_deref()), (shown, number));
        }
    }

    /// A label is no scan, and a group is a choice. What has a value of its own is named with the missing values.
    #[test]
    fn a_record_is_named_by_what_it_is() {
        let of = |kind: &str| kind_of_record(kind).map(|(why, what)| (why == Why::ScanResult, what));
        assert_eq!(of("cloud_group"), None);
        for (kind, value, what) in [
            (POINT_RESULT, true, "comparison point"),
            ("edge_comparison", true, "edge comparison"),
            ("slice_fit", true, "fit to a slice"),
            ("thickness_stats", true, "statistics of a wall thickness"),
            ("extremes", false, "largest deviations"),
            ("label", false, "label"),
            ("new", false, "scan result of a kind that this version does not know"),
        ] {
            assert_eq!(of(kind), Some((value, what)), "{kind}");
        }
    }

    /// Whatever member of a record says so, and however deep it is.
    #[test]
    fn limits_that_are_not_met_are_found_in_every_form() {
        let of = |text: &str| outside(&fid_canon::parse(text.as_bytes()).unwrap());
        for bad in [
            r#"{"inside":false}"#,
            r#"{"regions":[{"below":0,"above":0},{"below":0,"above":2}]}"#,
            r#"{"regions":[{"below":1,"above":0}]}"#,
            r#"{"decision":"NONCONFORMS"}"#,
            r#"{"result":{"outcome":"NONCONFORMS"}}"#,
        ] {
            assert!(of(bad), "{bad}");
        }
        for good in [
            r#"{"inside":true,"decision":"NOT_DECIDABLE"}"#,
            r#"{"regions":[{"below":0,"above":0,"within":5}]}"#,
            r#"{"side":"below","above":null}"#,
        ] {
            assert!(!of(good), "{good}");
        }
    }

    /// Every command that writes a result and takes limits, and where the first page finds what is outside of them. A
    /// new one has to be added here, and to the report.
    #[test]
    fn every_command_with_limits_is_known() {
        const LIMITS: [&str; 16] = [
            "threshold",
            "band",
            "min",
            "max",
            "lower",
            "upper",
            "lower_limit",
            "upper_limit",
            "lower_deviation",
            "upper_deviation",
            "limits",
            "tolerance",
            "tol",
            "usl",
            "lsl",
            "zone",
        ];
        let defs = fid_registry_build::declarations(&fid_registry_build::SOURCES).unwrap();
        /// Also inside of an object or a list of them.
        fn takes(of: &CValue) -> bool {
            let Obj(schema) = of else { return false };
            if ["items", "anyOf", "oneOf"].iter().filter_map(|key| schema.get(*key)).any(|of| match of {
                Arr(ways) => ways.iter().any(takes),
                one => takes(one),
            }) {
                return true;
            }
            let Some(Obj(of)) = schema.get("properties") else { return false };
            of.iter().any(|(key, of)| LIMITS.contains(&key.as_str()) || takes(of))
        }
        let writer = |def: &CValue| {
            let Obj(def) = def else { return None };
            let writes = def.get("side_effect") == Some(&Str("W2".to_owned()));
            let Some(Str(id)) = def.get("id").filter(|_| writes && def.get("params_schema").is_some_and(takes)) else {
                return None;
            };
            Some(id.clone())
        };
        let found: BTreeSet<String> = defs.iter().filter_map(|decl| writer(&decl.0)).collect();
        let known = [
            // When a fit ends, and from which size on something counts as a spike. No result is compared with it.
            "align.run_321_iterative",
            "align.run_rps_vector",
            // `places`: every kind of comparison point is a place of its own in the table.
            "compare.edge_create_points",
            "compare.point_create",
            "compare.thickness_create_points",
            // `limits_broken` above.
            "compare.thickness_stats",
            // `measured` and `data`: a value of its own in the table.
            "construct.relate_elements",
            // How closely a feature follows its model. No result is compared with it.
            "geo.extract_nominal",
            // The corners of a box, and what is selected.
            "mesh.clip_box",
            "mesh.remove_spikes",
            "mesh.select_curvature",
            // What a balloon of a drawing asks for. Its value is a result of its own.
            "report.add_balloon",
            "report.add_char_balloon",
        ];
        assert_eq!(found, known.map(str::to_owned).into());
    }

    #[test]
    fn what_is_open_is_said_the_worst_first() {
        let of = |open: &[(Open, usize)]| {
            Comparisons { all: vec![vec![]; 3], open: open.to_vec(), ..Default::default() }.first()
        };
        assert!(of(&[]).is_empty());
        let one = "Scan comparison 2 is outdated: its alignment, or what went into it, has changed since. Do not use \
                   the deviations; compare again.";
        assert_eq!(of(&[(Open::Outdated, 2)]), [one]);
        let all = of(&[(Open::Unfollowed, 2), (Open::Outdated, 1), (Open::Deleted, 3), (Open::Outdated, 3)]);
        let starts = [
            "The alignment of scan comparison 3 was deleted.",
            "Scan comparisons 1, 3 are outdated: their",
            "This project does not follow what became of the alignment of scan comparison 2: it can",
        ];
        assert_eq!(all.len(), starts.len());
        assert!(all.iter().zip(starts).all(|(said, start)| said.starts_with(start)), "{all:?}");
    }

    /// The first page says so of each, with the distance if it is known.
    #[test]
    fn points_too_far_away_to_be_judged_are_on_the_first_page() {
        let far = |of, far, farthest_m, least_m| {
            let points = Unjudged { far, farthest_m, least_m, radius_m: 0.0002, unmatched: 7, no_answer: 2 };
            Far::of(of, &points).unwrap()
        };
        assert!(far(1, 0, Some(0.), 0.).is_none());
        let first = |far: Vec<Far>| Comparisons { far, ..Default::default() }.first();
        let known = far(1, 105, Some(0.0004), 0.0004).unwrap();
        assert_eq!(
            first(vec![known]),
            ["105 measured points of scan comparison 1 were not judged, because the reference is more than 0.2000 mm \
              away: the farthest is 0.4000 mm away. The deviations of this comparison do not show this. \
              Compare again with a larger search distance."]
        );
        let some_unknown = first(vec![far(1, 105, None, 0.0004).unwrap()]).remove(0);
        assert!(some_unknown.contains("away: the farthest is at least 0.4000 mm away."), "{some_unknown}");
        // A distance that is not known, or that reads like the search distance, says nothing more.
        for unknown in [far(2, 1, None, 0.0002), far(2, 1, Some(0.000_200_01), 0.000_200_01)] {
            assert_eq!(
                first(vec![unknown.unwrap()]),
                ["1 measured point of scan comparison 2 was not judged, because the reference is more than 0.2000 mm \
                  away. The deviations of this comparison do not show this. Compare again with a larger search distance."]
            );
        }
        let many = (1..=7).map(|of| far(of, 3, Some(0.0004), 0.0004).unwrap()).collect();
        let said = first(many);
        assert_eq!(said.len(), 6);
        assert_eq!(said[5], "The same is true of points of 2 more scan comparisons.");
    }

    /// Points without an answer are not said to be too far away, and nothing says that a larger search distance helps.
    #[test]
    fn points_without_an_answer_are_on_the_first_page() {
        let first = |unanswered| Comparisons { unanswered, ..Default::default() }.first();
        assert_eq!(
            first(vec![(1, 1), (3, 2)]),
            [
                "1 measured point of scan comparison 1 was not judged, because no nearest point of the reference was \
                 found for it. No deviation is known there, and it is within no limits.",
                "2 measured points of scan comparison 3 were not judged, because no nearest point of the reference was \
                 found for them. No deviation is known there, and they are within no limits."
            ]
        );
        let said = first((1..=6).map(|of| (of, 1)).collect());
        assert_eq!((said.len(), said[5].as_str()), (6, "The same is true of points of 1 more scan comparison."));
    }

    #[test]
    fn every_doubt_about_an_alignment_has_words() {
        for code in fid_align::doubts::every().chain(["actual_not_an_input", "alignment_without_inputs"]) {
            let said = doubt(code);
            assert!(!said.contains(code) && !said.contains("does not know") && said.ends_with('.'), "{code}: {said}");
        }
        assert!(doubt("new").contains("does not know: new"));
    }

    #[test]
    fn everything_that_is_open_about_an_alignment_is_found() {
        // Who made it is no doubt about it.
        let behind = |current, deleted| Behind {
            kind: "Best fit".to_owned(),
            recalled: None,
            from: vec![],
            made_by: Some(("bot 1".to_owned(), false)),
            changed_by: None,
            current,
            deleted,
            in_doubt: false,
            old_origin: false,
            notes: vec![],
            said: BTreeMap::new(),
        };
        assert_eq!(Open::of("identity", None), []);
        assert_eq!(Open::of(ID, None), [Open::Unfollowed]);
        assert_eq!(Open::of(ID, Some(&behind(true, false))), []);
        assert_eq!(Open::of(ID, Some(&behind(false, false))), [Open::Outdated]);
        assert_eq!(Open::of(ID, Some(&behind(false, true))), [Open::Deleted]);
        let shown = alignment(ID, Some(&behind(false, true)), &[], &[]);
        assert!(shown.starts_with("DELETED: ") && !shown.contains("OUTDATED"), "{shown}");
    }
}
