//! What is told of a place on a scan (spec node `SCAN.CMP.CPT` REQ-020, REQ-023, D-130): what was measured around
//! it, as data and in words. It is never a verdict: a scan samples a surface, and nobody knows what lies between
//! its points.
//!
//! A project keeps only the data ([`Told::data`]). The words are made where somebody reads them, so another
//! wording changes no project.
use super::*;

/// What is told of a place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Told {
    /// `None` where nobody looked at the points around the place.
    pub around: Option<Around>,
    /// The search radius in metres.
    pub radius: f64,
    /// What is known against the alignment that placed the scan, by its codes; `None` when the project did not
    /// say by which one.
    pub pose: Option<Vec<String>>,
    /// The codes of what speaks against relying on the value ([`AGAINST`]).
    pub against: Vec<String>,
}

/// Every code against a value with its sentence and what helps, in the order in which they are told.
pub const AGAINST: [(&str, &str, Option<&str>); 11] = [
    (
        "no_match",
        "nothing was measured at the place that the value can be taken from",
        Some(
            "scan the place again or more densely, or compare the scan before points were removed. A mesh across a \
             gap is no measurement",
        ),
    ),
    ("points_outside_limits", "measured points of this face around the place are outside the limits", None),
    (
        "points_unclear",
        "there are points around the place that cannot be attributed to a face",
        Some(
            "look at the points that statement.unclear names. If they are dirt or belong to a fixture, leave them \
             out by name with a reason; else the part may have a defect there",
        ),
    ),
    (
        "points_not_judged",
        "the search for the nearest point of the nominal had no answer for points around the place",
        Some("look at these points: the part may have a defect there"),
    ),
    (
        "part_thinner_than_limits",
        "the limits reach through the part here, so that what lies behind it can be taken for the part",
        Some("give limits that are narrower than the part is thick, or scan the part without anything behind it"),
    ),
    ("surroundings_not_looked_at", "nobody looked at the measured points around the place", None),
    (
        "data_removed",
        "an earlier step removed measured data that this kind of value is not checked against",
        Some("use a mesh that was imported, or compare the original cloud at places on the surface"),
    ),
    (
        "shape_changed",
        "an earlier step such as smoothing or meshing may have moved the surface across a limit",
        Some(
            "compare the original cloud at places on the surface, or repeat that step with smaller cells or a \
             smaller deviation",
        ),
    ),
    ("pose_in_doubt", "it is in doubt or not known how well the scan is placed", None),
    ("no_governing_spec", "no standard is named that says how the value has to be measured", None),
    ("no_uncertainty", "no uncertainty was evaluated", None),
];

/// Rounded up: for a size of which no more may be claimed than is known.
fn up_to(metres: f64) -> String {
    format!("{:.2} mm", (metres * 1e5 - 1e-6).ceil() / 100. + 0.)
}
fn mm(metres: f64) -> String {
    format!("{:.2} mm", metres * 1e3 + 0.)
}
fn points(n: u64) -> String {
    if n == 1 {
        "1 point".to_owned()
    } else {
        format!("{n} points")
    }
}
fn were(n: u64) -> &'static str {
    if n == 1 {
        "was"
    } else {
        "were"
    }
}

/// In which coordinates the points were taken, as the end of a sentence.
fn whence(pose: Option<&[String]>) -> &'static str {
    let has = |code: &str| pose.is_some_and(|p| p.iter().any(|c| c == code));
    match pose {
        None => "",
        Some(_) if has("not_aligned") => ", in the coordinates that the scan came in",
        Some(_) if has("made_from_this_scan") => ", in this alignment, which was fitted to this same scan",
        Some(_) => ", in this alignment",
    }
}

/// The sentences for a person. `radius` is the search radius in metres. They say what is in the file and nothing
/// about what lies between its points.
fn words(around: Option<&Around>, radius: f64, pose: Option<&[String]>) -> String {
    let Some(a) = around else {
        return "Nobody looked at the measured points around this place.".to_owned();
    };
    let all = a.within + a.outside;
    let whence = whence(pose);
    let mut said = Vec::new();
    said.push(match (a.within, a.outside) {
        (0, 0) if a.unplaced + a.no_answer > 0 => "No point of this face could be judged.".to_owned(),
        (0, 0) => format!("No point in the file is taken for this face within {} of the place.", mm(radius)),
        (_, 0) if all == 1 => {
            format!("The only point in the file that is taken for this face lies within the limits{whence}.")
        }
        (_, 0) => format!("All {all} points in the file that are taken for this face lie within the limits{whence}."),
        (_, out) => {
            let lies = if out == 1 { "lies" } else { "lie" };
            format!("{out} of {all} points in the file that are taken for this face {lies} outside the limits{whence}.")
        }
    });
    if a.nothing_here && all > 0 {
        let how = if a.unplaced + a.no_answer > 0 { "No point that could be judged" } else { "None of them" };
        said.push(format!("{how} was measured right at the place."));
    }
    if a.unclear > 0 {
        said.push(format!(
            "{} up to {} off, and the program cannot tell whether {} to this face.",
            if a.unclear == 1 { "1 point lies".to_owned() } else { format!("{} points lie", a.unclear) },
            up_to(a.unclear_farthest),
            if a.unclear == 1 { "it belongs" } else { "they belong" }
        ));
    }
    if a.behind > 0 {
        let lie = if a.behind == 1 { "it lies" } else { "they lie" };
        said.push(format!("{} {} not judged: {lie} beside or behind the part.", points(a.behind), were(a.behind)));
    }
    if a.unplaced > 0 {
        said.push(format!(
            "{} {} not judged: it is in doubt how their scan lies to the others.",
            points(a.unplaced),
            were(a.unplaced)
        ));
    }
    if a.no_answer > 0 {
        said.push(format!(
            "{} {} not judged: the search for the nearest point of the nominal had no answer there.",
            points(a.no_answer),
            were(a.no_answer)
        ));
    }
    if a.left_out > 0 {
        let outside = match a.left_out_outside {
            0 => String::new(),
            n => format!(", {n} of them outside the limits"),
        };
        said.push(format!("{} {} left out by name{outside}.", points(a.left_out), were(a.left_out)));
    }
    let size = match a.could_miss {
        // Rounded up, so that it never says more than is known.
        Some(size) => {
            format!("A defect narrower than about {} could be missed.", up_to(size))
        }
        None => "How large a defect could be missed here is not known.".to_owned(),
    };
    said.extend(a.sized.then_some(size));
    if let Some(t) = a.thin {
        said.push(format!(
            "The part is only {} thick here and the limits reach through it: something right behind it, such as a \
             table, could have been measured in its place.",
            mm(t)
        ));
    }
    said.join(" ")
}

/// A doubt about the alignment, in words. A project of a later version can have others.
fn doubt(code: &str) -> String {
    match code {
        "coarse_alignment" => "The alignment is only a rough one.".to_owned(),
        "poor_fit" => "The parts fit badly in the alignment.".to_owned(),
        "actual_not_an_input" => "The alignment was made from another scan.".to_owned(),
        "input_in_doubt" => {
            "A feature that the alignment was made from is in doubt: the value of that feature in the project says why."
                .to_owned()
        }
        "alignment_without_inputs" => {
            "The alignment was made from numbers only, so nothing shows that it belongs to this scan.".to_owned()
        }
        "fits_another_way" => "The part also fits another way, and nobody has said which is right.".to_owned(),
        // The first sentence says it.
        "made_from_this_scan" => String::new(),
        "not_aligned" => "The scan was read in the coordinates that it came in, without an alignment.".to_owned(),
        "better_place" => "Turned or moved, the scan would fit better than in this alignment.".to_owned(),
        "moved_to_better_place" => "The alignment left the place where it settled first, because another one fits better.".to_owned(),
        "lock_holds_beside" => "The points lie beside the place where a lock holds the alignment: check the value that is locked.".to_owned(),
        "lock_not_shown" => "No point shows whether the value that is locked in the alignment is right.".to_owned(),
        "held_by_lock" => "Only a lock holds the alignment in one direction, and no point of the scan does.".to_owned(),
        "other_unit" => "The scan and its reference differ in size as two units do.".to_owned(),
        "points_without_answer" => "The reference has no answer for some of the points, which could change the alignment.".to_owned(),
        "far_points" => "A group of points is far off in the alignment: a defect, something that lies on the part, or a wrong place.".to_owned(),
        "faces_not_scanned" => "Some of the faces that were chosen for the alignment have no points of the scan.".to_owned(),
        "covers_part" => "The scan covers a small part of the reference, which can fit in several places.".to_owned(),
        "part_not_scanned" => "Some of the reference has no points of the scan: it was not scanned, or is missing on the part.".to_owned(),
        "weakly_held" => "The points hardly hold the alignment in one direction, so the position in that direction says little.".to_owned(),
        "can_slide" => "The scan can move along the part and fit about as well, so the position that way is not determined.".to_owned(),
        "few_points_hold" => "The position in one direction rests on few of the points.".to_owned(),
        "fit_not_checked" => "The scan has too few points to tell whether it lies on the right faces of the part.".to_owned(),
        "few_directions" => "Too few points show which way the faces look, so only their distances speak for the alignment.".to_owned(),
        "not_judged" => "An earlier version of the program made the alignment and did not look whether it is in the right place.".to_owned(),
        "other_places_not_tried" => "Nobody tried whether the part also lies elsewhere, so a wrong place that fits well does not show.".to_owned(),
        "symmetric_part" => "The part looks the same in another place, so the scan cannot tell which way round it lies.".to_owned(),
        "unsure_origin" => "The origin of the alignment hangs on elements that hardly fix it.".to_owned(),
        "unsure_direction" => "An element of the alignment could as well look the other way, which would turn the part round.".to_owned(),
        "place_ignored" => "The origin of the alignment is beside one of its elements, which gives a direction only.".to_owned(),
        "old_321_origin" => "An earlier version of the program calculated this 3-2-1, and its origin can be wrong. Run it again.".to_owned(),
        other => format!("The project recorded a doubt about the alignment that this version does not know: {other}."),
    }
}

/// The sentences about the alignment.
fn placed(doubts: &[String]) -> String {
    let has = |code: &str| doubts.iter().any(|d| d == code);
    // What nobody stated is said to be unknown, never taken for good.
    let open = match (has("not_aligned"), has("fits_another_way")) {
        (true, _) => None,
        (_, true) => Some("The alignment states no uncertainty."),
        _ => Some("The alignment states neither an uncertainty nor whether the part also fits another way."),
    };
    let all: Vec<String> =
        doubts.iter().map(|code| doubt(code)).filter(|s| !s.is_empty()).chain(open.map(str::to_owned)).collect();
    all.join(" ")
}

fn named(all: &[(Uuid, u64, f64)], what: &'static str) -> CValue {
    let one = |(id, i, d): &(Uuid, u64, f64)| obj([(what, CValue::Num(*d)), ("point", text(&format!("{id}:{i}")))]);
    CValue::Arr(all.iter().map(one).collect())
}
fn some(is: bool, v: f64) -> CValue {
    if is {
        CValue::Num(v)
    } else {
        CValue::Null
    }
}

fn read(v: Option<&CValue>) -> Option<f64> {
    if let Some(CValue::Num(x)) = v {
        Some(*x)
    } else {
        None
    }
}
fn count(v: u64) -> CValue {
    CValue::Num(v as f64)
}
fn strings(v: &[String]) -> CValue {
    CValue::Arr(v.iter().map(|s| text(s)).collect())
}
fn texts(v: Option<&CValue>) -> Option<Vec<String>> {
    let Some(CValue::Arr(all)) = v else { return None };
    all.iter().map(|v| if let CValue::Str(s) = v { Some(s.clone()) } else { None }).collect()
}

impl Told {
    /// The sentences for a person.
    pub fn words(&self) -> String {
        let around = words(self.around.as_ref(), self.radius, self.pose.as_deref());
        match &self.pose {
            Some(doubts) if self.around.is_some() => format!("{around} {}", placed(doubts)),
            _ => around,
        }
    }

    /// What a project keeps; lengths are in metres.
    pub fn data(&self) -> CValue {
        let mut out = BTreeMap::from([
            ("against".to_owned(), strings(&self.against)),
            ("pose_doubts".to_owned(), self.pose.as_deref().map_or(CValue::Null, strings)),
            ("search_radius".to_owned(), CValue::Num(self.radius)),
        ]);
        if let Some(a) = &self.around {
            let given = |members: [(&str, CValue); 8]| {
                let is = |(k, v): &(&str, CValue)| *k != "no_answer" || *v != CValue::Null;
                CValue::Obj(members.into_iter().filter(is).map(|(k, v)| (k.to_owned(), v)).collect())
            };
            let deviation = |k: usize| a.deviations.and_then(|d| d.get(k).copied()).map_or(CValue::Null, CValue::Num);
            let members = [
                (
                    "this_face",
                    obj([
                        ("within_limits", count(a.within)),
                        ("outside_limits", count(a.outside)),
                        ("smallest", deviation(0)),
                        ("middle", deviation(1)),
                        ("largest", deviation(2)),
                        ("worst", named(&a.worst, "deviation")),
                    ]),
                ),
                (
                    "unclear",
                    obj([
                        ("count", count(a.unclear)),
                        ("farthest", some(a.unclear > 0, a.unclear_farthest)),
                        ("points", named(&a.unclear_points, "distance")),
                    ]),
                ),
                (
                    "not_judged",
                    // The points without an answer only where there are some: what an earlier version kept of the
                    // same place is then still the same.
                    given([
                        ("beside_or_behind", count(a.behind)),
                        ("farthest", some(a.behind > 0, a.behind_farthest)),
                        ("other_faces", count(a.elsewhere)),
                        ("scan_in_doubt", count(a.unplaced)),
                        ("no_answer", some(a.no_answer > 0, a.no_answer as f64)),
                        ("left_out", count(a.left_out)),
                        ("left_out_outside_limits", count(a.left_out_outside)),
                        ("left_out_worst", some(a.left_out_outside > 0, a.left_out_worst)),
                    ]),
                ),
                ("could_miss", a.could_miss.map_or(CValue::Null, CValue::Num)),
                ("measured_at_the_place", CValue::Bool(!a.nothing_here)),
                ("thinner_than_limits", a.thin.map_or(CValue::Null, CValue::Num)),
            ];
            let given = members.into_iter().filter(|(k, _)| *k != "could_miss" || a.sized);
            out.extend(given.map(|(k, v)| (k.to_owned(), v)));
        }
        CValue::Obj(out)
    }

    /// Reads [`Told::data`] back; `None` when it is something else.
    pub fn of(data: &CValue) -> Option<Told> {
        let CValue::Obj(o) = data else { return None };
        let of = |k: &str| if let Some(CValue::Obj(o)) = o.get(k) { Some(o) } else { None };
        let around = match of("this_face") {
            None => None,
            Some(face) => {
                let (unclear, other) = (of("unclear")?, of("not_judged")?);
                let n = |from: &BTreeMap<String, CValue>, k: &str| read(from.get(k)).map(|v| v as u64);
                let list = |from: Option<&CValue>, what: &str| {
                    let Some(CValue::Arr(all)) = from else { return None };
                    let one = |v: &CValue| {
                        let CValue::Obj(o) = v else { return None };
                        let Some(CValue::Str(point)) = o.get("point") else { return None };
                        let (id, i) = point.split_once(':')?;
                        Some((Uuid::parse(id).ok()?, i.parse().ok()?, read(o.get(what))?))
                    };
                    all.iter().map(one).collect::<Option<Vec<_>>>()
                };
                let three = ["smallest", "middle", "largest"].map(|k| read(face.get(k)));
                Some(Around {
                    within: n(face, "within_limits")?,
                    outside: n(face, "outside_limits")?,
                    deviations: if let [Some(a), Some(b), Some(c)] = three { Some([a, b, c]) } else { None },
                    worst: list(face.get("worst"), "deviation")?,
                    unclear: n(unclear, "count")?,
                    unclear_points: list(unclear.get("points"), "distance")?,
                    unclear_farthest: read(unclear.get("farthest")).unwrap_or(0.),
                    behind: n(other, "beside_or_behind")?,
                    behind_farthest: read(other.get("farthest")).unwrap_or(0.),
                    elsewhere: n(other, "other_faces")?,
                    unplaced: n(other, "scan_in_doubt")?,
                    // Not in what was kept before there was such a count.
                    no_answer: n(other, "no_answer").unwrap_or(0),
                    left_out: n(other, "left_out")?,
                    left_out_outside: n(other, "left_out_outside_limits")?,
                    left_out_worst: read(other.get("left_out_worst")).unwrap_or(0.),
                    could_miss: read(o.get("could_miss")),
                    sized: o.contains_key("could_miss"),
                    thin: read(o.get("thinner_than_limits")),
                    nothing_here: o.get("measured_at_the_place") != Some(&CValue::Bool(true)),
                })
            }
        };
        Some(Told {
            around,
            radius: read(o.get("search_radius"))?,
            pose: texts(o.get("pose_doubts")),
            against: texts(o.get("against"))?,
        })
    }

    /// What speaks against relying on the value, each with its sentence and what helps.
    pub fn reasons(&self) -> impl Iterator<Item = (&'static str, &'static str, Option<&'static str>)> + '_ {
        AGAINST.into_iter().filter(|(code, ..)| self.against.iter().any(|c| c == code))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Whatever an alignment can have against it has a sentence, and not the one for a doubt of a later version.
    #[test]
    fn every_doubt_about_an_alignment_has_words() {
        for code in fid_align::doubts::every().chain(["actual_not_an_input", "alignment_without_inputs"]) {
            let said = placed(&[code.to_owned()]);
            assert!(!said.contains(code) && !said.contains("does not know"), "{code}: {said}");
            assert!(doubt(code).ends_with('.'), "{code}");
        }
        assert!(placed(&["new".to_owned()]).contains("does not know: new"));
    }

    /// What a project keeps comes back whole, and the words name what nobody stated.
    #[test]
    fn data_and_words() {
        let point = (Uuid::parse("019a9a9b-0004-7001-8000-000000000001").unwrap(), 7, 0.0003);
        let around = Around {
            within: 211,
            outside: 1,
            deviations: Some([-0.00001, 0., 0.0003]),
            worst: vec![point],
            unclear: 1,
            unclear_points: vec![point],
            unclear_farthest: 0.0003,
            behind: 34,
            behind_farthest: 0.01,
            no_answer: 2,
            could_miss: Some(0.000591),
            sized: true,
            thin: None,
            ..Around::default()
        };
        let mut told = Told { around: Some(around), radius: 0.001, pose: None, against: vec!["points_unclear".into()] };
        for pose in [None, Some(vec![]), Some(vec!["fits_another_way".to_owned()]), Some(vec!["not_aligned".into()])] {
            told.pose = pose;
            assert_eq!(Told::of(&told.data()), Some(told.clone()));
        }
        told.pose = Some(vec![]);
        assert_eq!(
            told.words(),
            "1 of 212 points in the file that are taken for this face lies outside the limits, in this alignment. 1 point lies up to 0.30 mm off, and the \
             program cannot tell whether it belongs to this face. 34 points were not judged: they lie beside or \
             behind the part. 2 points were not judged: the search for the nearest point of the nominal had no answer \
             there. A defect narrower than about 0.60 mm could be missed. The alignment states neither an \
             uncertainty nor whether the part also fits another way."
        );
        told.pose = Some(vec!["fits_another_way".to_owned()]);
        assert!(told
            .words()
            .contains("also fits another way, and nobody has said which is right. The alignment states no"));
        assert_eq!(told.reasons().map(|r| r.0).collect::<Vec<_>>(), ["points_unclear"]);
        // Where no size is worked out, none is spoken of.
        if let Some(a) = &mut told.around {
            (a.sized, a.could_miss) = (false, None);
        }
        told.pose = Some(vec!["made_from_this_scan".to_owned()]);
        assert_eq!(Told::of(&told.data()), Some(told.clone()));
        let words = told.words();
        assert!(!words.contains("defect") && !words.contains("missed"), "{words}");
        assert!(words.contains("in this alignment, which was fitted to this same scan."), "{words}");
        told.around = None;
        assert_eq!(Told::of(&told.data()), Some(told));
    }
}
