//! Names and places of the elements that no command lists (D-069). The bus lists imported and
//! constructed elements; what scan commands make comes with the display frame, with the command
//! and its inputs. The tree puts each of them under the element it was made from, and says what it
//! is in words.
use fid_compose::{Fit, Made};
use fid_shell::{Args, ElementState, ElementTree, MessageId, ResultOutcome, TreeRowModel, UiNumber, UiText};
use std::collections::{BTreeMap, BTreeSet};

/// The message that says what a command makes.
fn what(made: &Made) -> &'static str {
    let name = made.command.split('@').next().unwrap_or_default();
    match name {
        "cloud.estimate_normals" => "desktop.made.normals",
        "cloud.orient_normals" => "desktop.made.oriented",
        "cloud.remove_outliers" => "desktop.made.cleaned",
        "cloud.register_global" => "desktop.made.registered",
        "mesh.polygonize_cloud" => "desktop.made.surface",
        "mesh.invert_normals" => "desktop.made.turned",
        "mesh.smooth" => "desktop.made.smoothed",
        "mesh.fill_hole" | "mesh.fill_holes" => "desktop.made.filled",
        "mesh.remove_noise" | "mesh.remove_spikes" => "desktop.made.cleaned",
        _ if name.starts_with("cloud.subsample") => "desktop.made.thinned",
        _ => kind(made.kind),
    }
}

/// The message for a doubt about an alignment. The code itself is never shown.
pub(crate) fn doubt(code: &str) -> &'static str {
    match code {
        "coarse_alignment" => "desktop.doubt.coarse",
        "poor_fit" => "desktop.doubt.poor_fit",
        "actual_not_an_input" => "desktop.doubt.other_scan",
        "fits_another_way" => "desktop.doubt.another_way",
        crate::fits::ABOVE_BEST => "desktop.doubt.above_best",
        "final_state_unobservable" => "desktop.doubt.can_slide",
        "alignment_without_inputs" => "desktop.doubt.no_scan",
        _ => "desktop.doubt.other",
    }
}

/// The message with the name of a type.
pub(crate) fn kind(kind: &str) -> &'static str {
    match kind {
        "scan.cloud" => "desktop.kind.cloud",
        "scan.mesh" | "geo.mesh" => "desktop.kind.mesh",
        "scan.field" => "desktop.kind.field",
        "scan.alignment" => "desktop.kind.alignment",
        "scan.cad" => "desktop.kind.cad",
        "report" => "desktop.kind.report",
        "scan.section" => "desktop.kind.section",
        "scan.slice" => "desktop.kind.slice",
        "scan.thickness" => "desktop.kind.thickness",
        "scan.selection" => "desktop.kind.selection",
        "scan.label" => "desktop.kind.label",
        "scan.extremes" => "desktop.kind.extremes",
        "scan.result" => "desktop.kind.result",
        "element.point_set" => "desktop.kind.points",
        _ => "desktop.kind.other",
    }
}

/// Whether nothing is drawn for a type.
pub(crate) fn shapeless(kind: &str) -> bool {
    fid_shell::tree::eltree::NO_SHAPE.contains(&kind)
}

pub(crate) fn say(text: &dyn UiText, id: &str, args: &Args) -> String {
    MessageId::parse(id).map(|id| text.message(&id, args).into_owned()).unwrap_or_default()
}

/// The label of the control that shows what the host has to tell.
pub(crate) fn remarks(text: &dyn UiText, count: usize) -> String {
    let count = UiNumber::Count(i64::try_from(count).unwrap_or(i64::MAX));
    say(text, "desktop.remarks", &Args::new().with_ui_number("count", count))
}

/// Whether an importer made the name up from the numbers inside the file.
fn made_up(row: &TreeRowModel) -> bool {
    let numbers = row.name.strip_prefix("3mf-");
    row.name.is_empty() || numbers.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
}

/// The rows of the project: those that are listed, and one for each element of `made`, which has
/// no stored name. With them come the labels: the file that an element was read from, or the words for its
/// type, where its name is missing or made up, and numbers where rows in the same place would look alike.
pub(crate) fn with_made(
    mut rows: Vec<TreeRowModel>,
    made: &[Made],
    fits: &[Fit],
    reports: &[(fid_uuid::Uuid, String)],
    files: &BTreeMap<fid_uuid::Uuid, String>,
    text: &dyn UiText,
) -> (Vec<TreeRowModel>, BTreeMap<String, String>) {
    let mut labels: BTreeMap<String, String> = BTreeMap::new();
    for row in &rows {
        let words = row.kind != "group" && made_up(row);
        let file = || fid_uuid::Uuid::parse(&row.entity_id).ok().and_then(|id| files.get(&id).cloned());
        let own =
            if words { file().unwrap_or_else(|| say(text, kind(&row.kind), &Args::new())) } else { row.name.clone() };
        // Groups above that have no row of their own.
        let label = row.within.iter().cloned().chain([own]).collect::<Vec<_>>().join(" / ");
        labels.insert(row.entity_id.clone(), label);
    }
    number(&rows, &mut labels, text);
    // The element that a chain of commands started from.
    let mut start: BTreeMap<String, String> = labels.keys().map(|id| (id.clone(), id.clone())).collect();
    let mut extra = Vec::new();
    let mut states: BTreeMap<String, ElementState> = rows.iter().map(|r| (r.entity_id.clone(), r.state)).collect();
    for m in made {
        let id = m.element.to_string();
        if labels.contains_key(&id) {
            continue;
        }
        let from: Vec<String> = m.from.iter().map(ToString::to_string).collect();
        let parent = from.first().and_then(|f| start.get(f)).cloned();
        let other = from.get(1).and_then(|f| labels.get(start.get(f).unwrap_or(f)));
        let label = match (m.kind, other) {
            ("scan.field", Some(other)) => say(text, "desktop.made.field", &Args::new().with_text("name", other)),
            ("scan.alignment", Some(other)) => say(text, "desktop.made.aligned", &Args::new().with_text("name", other)),
            _ => say(text, what(m), &Args::new()),
        };
        // The project does not follow it, but it is no better than what it was made from.
        let sound = |f: &String| states.get(f).is_none_or(|s| *s == ElementState::Current);
        // Nor is a comparison whose alignment has changed since.
        let placed = m.alignment.as_ref().is_none_or(|a| a.current != Some(false));
        let state = if placed && from.iter().all(sound) { ElementState::Current } else { ElementState::Outdated };
        states.insert(id.clone(), state);
        start.insert(id.clone(), parent.clone().unwrap_or_else(|| id.clone()));
        labels.insert(id.clone(), label);
        extra.push(TreeRowModel {
            entity_id: id,
            parent,
            kind: m.kind.into(),
            name: String::new(),
            status: ResultOutcome::NotEvaluated,
            state,
            within: Vec::new(),
            visible: true,
        });
    }
    for (id, title) in reports {
        let id = id.to_string();
        labels.insert(id.clone(), say(text, "desktop.made.report", &Args::new().with_text("name", title)));
        extra.push(TreeRowModel {
            entity_id: id,
            parent: None,
            kind: "report".into(),
            name: String::new(),
            status: ResultOutcome::NotEvaluated,
            state: ElementState::Current,
            within: Vec::new(),
            visible: true,
        });
    }
    // An alignment stands under what it moves.
    for fit in fits {
        let id = fit.id.to_string();
        if labels.contains_key(&id) {
            continue;
        }
        let moved = fit.measured.map(|m| m.to_string());
        let onto = fit.reference.and_then(|r| labels.get(&r.to_string()));
        let label = match onto {
            Some(onto) if fit.coarse && matches!(fit.status.as_str(), "ok" | "outdated") => {
                say(text, "desktop.made.roughly", &Args::new().with_text("name", onto))
            }
            Some(onto) if matches!(fit.status.as_str(), "ok" | "outdated") => {
                say(text, "desktop.made.aligned", &Args::new().with_text("name", onto))
            }
            Some(onto) => say(text, "desktop.made.not_aligned", &Args::new().with_text("name", onto)),
            None => say(text, kind("scan.alignment"), &Args::new()),
        };
        labels.insert(id.clone(), label);
        extra.push(TreeRowModel {
            entity_id: id,
            parent: moved.and_then(|m| start.get(&m).cloned()),
            kind: "scan.alignment".into(),
            name: String::new(),
            status: ResultOutcome::NotEvaluated,
            state: match fit.status.as_str() {
                "ok" => ElementState::Current,
                "outdated" => ElementState::Outdated,
                _ => ElementState::Failed,
            },
            within: Vec::new(),
            visible: true,
        });
    }
    rows.extend(extra);
    // Once more over all of them: a made element can stand beside a listed one.
    number(&rows, &mut labels, text);
    (rows, labels)
}

/// The label of an element after those of all that it stands in: the numbers in the tree tell rows of
/// one place apart, and only the whole path tells it from every other row.
pub(crate) fn path(tree: &ElementTree, id: &str) -> Option<String> {
    let mut words = vec![tree.label(id)?];
    let mut above = tree.row(id).and_then(|r| r.parent.clone());
    while let Some(label) = above.as_deref().filter(|_| words.len() < 64).and_then(|p| tree.label(p)) {
        words.insert(0, label);
        above = above.and_then(|p| tree.row(&p)?.parent.clone());
    }
    Some(words.join(" / "))
}

/// Numbers the labels that are the same in one place. A number that would make a label another row
/// has already is left out.
fn number(rows: &[TreeRowModel], labels: &mut BTreeMap<String, String>, text: &dyn UiText) {
    // Rows whose parent has no row stand together at the top.
    let listed: BTreeSet<&String> = rows.iter().map(|r| &r.entity_id).collect();
    let mut places: BTreeMap<Option<&String>, BTreeMap<String, Vec<&String>>> = BTreeMap::new();
    for row in rows {
        let label = labels.get(&row.entity_id).cloned().unwrap_or_default();
        places
            .entry(row.parent.as_ref().filter(|p| listed.contains(p)))
            .or_default()
            .entry(label)
            .or_default()
            .push(&row.entity_id);
    }
    for place in places.values() {
        let taken: BTreeSet<&String> = place.keys().collect();
        for (name, ids) in place.iter().filter(|(_, ids)| ids.len() > 1) {
            let numbered = (1..).map(|n| {
                let args = Args::new().with_text("name", name).with_ui_number("number", UiNumber::Count(n));
                say(text, "desktop.made.numbered", &args)
            });
            for (id, label) in ids.iter().zip(numbered.filter(|label| !taken.contains(label))) {
                labels.insert((*id).clone(), label);
            }
        }
    }
}

/// The places at which a name differs from the others of `all`, in characters: as few as tell it from each.
fn telling(name: &[char], all: &[String]) -> Vec<usize> {
    let others = all.iter().map(|other| other.chars().collect::<Vec<char>>());
    // Each with how long they begin alike.
    let shared = |other: &Vec<char>| name.iter().zip(other).take_while(|(a, b)| a == b).count();
    let others = others.filter(|other| other != name).map(|other| (shared(&other), other));
    let mut alike: Vec<(usize, Vec<char>)> = others.collect();
    // Behind a part of another length the same letters stand at other places: there both ends count.
    let tells = |at: usize, (first, other): &(usize, Vec<char>)| {
        let is_other = |to: Option<usize>| to.and_then(|to| other.get(to)) != name.get(at);
        let from_end = (at + other.len()).checked_sub(name.len());
        at == *first || (at > *first && is_other(Some(at)) && is_other(from_end))
    };
    let mut out = Vec::new();
    while !alike.is_empty() {
        // The place that tells it from the most of them. One can only be longer: then that is seen at the end.
        let differs = |at: usize| alike.iter().filter(|other| tells(at, other)).count();
        let Some(at) = (0..=name.len()).max_by_key(|at| (differs(*at), std::cmp::Reverse(*at))) else { break };
        out.push(at);
        alike.retain(|other| !tells(at, other));
    }
    out.sort_unstable();
    out
}

/// A name that is too long, as much of it as `fits`: its beginning, and where it differs from the names that are
/// like it. Two names that differ only behind a long beginning would look the same otherwise.
pub(crate) fn cut(name: &str, all: &[String], dots: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(name) {
        return name.to_string();
    }
    let letters: Vec<char> = name.chars().collect();
    let at: Vec<usize> = telling(&letters, all).into_iter().map(|at| at.min(letters.len().saturating_sub(1))).collect();
    let text = |part: &[char]| part.iter().collect::<String>();
    // What tells them apart has to be seen with a little of what follows.
    let shown = |keep: usize| {
        let last = at.last().copied().unwrap_or(0);
        if last + 3 <= keep {
            return format!("{}{dots}", text(&letters[..keep]).trim_end());
        }
        let head = keep / (at.len().max(1) + 2);
        let behind = || at.iter().filter(|at| **at >= head);
        let each = ((keep - head) / behind().count().max(1)).max(1);
        let mut parts: Vec<[usize; 2]> = vec![[0, head]];
        for at in behind() {
            let from = at.saturating_sub(each / 4).clamp(head, (letters.len() - each).max(head));
            match parts.last_mut().filter(|[_, end]| *end > 0 && from <= *end) {
                Some([_, end]) => *end = (*end).max(from + each),
                None => parts.push([from, from + each]),
            }
        }
        let is_whole = parts.last().is_some_and(|[_, end]| *end >= letters.len());
        let parts = parts.iter().map(|[from, end]| text(&letters[*from..(*end).min(letters.len())]));
        let all = parts.map(|part| part.trim_end().to_string()).collect::<Vec<_>>().join(dots);
        format!("{all}{}", if is_whole { "" } else { dots })
    };
    // The more is kept the wider it is, so the most that fits is found by halving. A form with two cuts is a
    // little wider than one with a single cut, so the last steps are tried one by one.
    let (mut low, mut high) = (0, letters.len());
    while low + 1 < high {
        let middle = (low + high) / 2;
        if fits(&shown(middle)) {
            low = middle;
        } else {
            high = middle;
        }
    }
    for keep in (1..=(low + 3).min(letters.len().saturating_sub(1))).rev().take(8) {
        let shown = shown(keep);
        if fits(&shown) {
            return shown;
        }
    }
    if fits(dots) {
        dots.to_string()
    } else {
        String::new()
    }
}

/// What the elements with a colour map were made from and compared with, all the way back. Their
/// shapes lie on or in the coloured surface and would cover its colours.
pub(crate) fn behind(made: &[Made], coloured: &BTreeSet<String>, fields: &BTreeSet<String>) -> BTreeSet<String> {
    let from: BTreeMap<String, &Made> = made.iter().map(|m| (m.element.to_string(), m)).collect();
    let mut open: Vec<String> = coloured.iter().chain(fields).cloned().collect();
    let mut out = BTreeSet::new();
    while let Some(id) = open.pop() {
        for source in from.get(&id).iter().flat_map(|m| &m.from).map(ToString::to_string) {
            if out.insert(source.clone()) {
                open.push(source);
            }
        }
    }
    out.retain(|id| !coloured.contains(id));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_cut_still_tells_it_from_the_others() {
        let all: Vec<String> =
            ["Gehaeuse_Oberteil_Messung_2026_A.stl", "Gehaeuse_Oberteil_Messung_2027_A.stl", "Deckel.stl"]
                .map(String::from)
                .into();
        let cut_to = |name: &str, most: usize| cut(name, &all, "\u{2026}", |t| t.chars().count() <= most);
        for most in 9..36 {
            let [a, b] = [0, 1].map(|i| cut_to(&all[i], most));
            assert!(a != b && a.contains("26") && b.contains("27") && a.starts_with("Ge"), "{most}: {a} {b}");
            assert!(a.chars().count() <= most);
        }
        assert_eq!(cut_to(&all[0], 36), all[0]);
        // One that is like no other loses its end.
        assert_eq!(cut_to("Deckel.stl", 8), "Deckel.\u{2026}");
        assert_eq!(cut_to(&all[0], 0), "");
        // Names that differ in several places show each of them that is needed.
        let mut all: Vec<String> = Vec::new();
        for (side, part) in [("Left", 1), ("Left", 2), ("Rigt", 1), ("Rigt", 2)] {
            all.push(format!("Messung_Gehaeuse_{side}_Oberteil_Serie_Halle_Sieben_2026_Teil_{part}"));
        }
        for most in 20..60 {
            let cuts: BTreeSet<String> =
                all.iter().map(|n| cut(n, &all, "\u{2026}", |t| t.chars().count() <= most)).collect();
            assert_eq!(cuts.len(), 4, "{most}: {cuts:?}");
        }
        // Five places, of which the most frequent difference is not the last.
        let mut all: Vec<String> = Vec::new();
        for side in ["Links", "Rechts"] {
            for (op, day) in [("Op10", 12), ("Op10", 13), ("Op20", 12), ("Op20", 13)] {
                all.extend([1, 2, 11].map(|n| format!("Gehaeuse_{side}_{op}_2026-01-{day}_Scan_{n:03}.3mf")));
            }
        }
        for most in 24..60 {
            let cuts: BTreeSet<String> =
                all.iter().map(|n| cut(n, &all, "\u{2026}", |t| t.chars().count() <= most)).collect();
            assert_eq!(cuts.len(), all.len(), "{most}: {cuts:?}");
        }
        // The same name twice is no difference.
        let twice = ["Gehaeuse".to_string(), "Gehaeuse".to_string()];
        assert_eq!(cut("Gehaeuse", &twice, "...", |t| t.len() <= 6), "Geh...");
    }
}
