//! Names and places of the elements that no command lists (D-069). The bus lists imported and
//! constructed elements; what scan commands make comes with the display frame, with the command
//! and its inputs. The tree puts each of them under the element it was made from, and says what it
//! is in words.
use fid_compose::Made;
use fid_shell::{Args, MessageId, ResultOutcome, TreeRowModel, UiNumber, UiText};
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
        "mesh.smooth" => "desktop.made.smoothed",
        "mesh.fill_hole" | "mesh.fill_holes" => "desktop.made.filled",
        "mesh.remove_noise" | "mesh.remove_spikes" => "desktop.made.cleaned",
        _ if name.starts_with("cloud.subsample") => "desktop.made.thinned",
        _ => kind(made.kind),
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
        "element.point_set" => "desktop.kind.points",
        _ => "desktop.kind.other",
    }
}

pub(crate) fn say(text: &dyn UiText, id: &str, args: &Args) -> String {
    MessageId::parse(id).map(|id| text.message(&id, args).into_owned()).unwrap_or_default()
}

/// Whether an importer made the name up from the numbers inside the file.
fn made_up(row: &TreeRowModel) -> bool {
    let numbers = row.name.strip_prefix("3mf-");
    row.name.is_empty() || numbers.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
}

/// The rows of the project: those that are listed, and one for each element of `made`. Rows with
/// the same name in the same place are numbered, so no two of them look alike.
pub(crate) fn with_made(mut rows: Vec<TreeRowModel>, made: &[Made], text: &dyn UiText) -> Vec<TreeRowModel> {
    for row in rows.iter_mut().filter(|r| r.kind != "group" && made_up(r)) {
        row.name = say(text, kind(&row.kind), &Args::new());
    }
    number(&mut rows, text);
    let mut names: BTreeMap<String, String> = rows.iter().map(|r| (r.entity_id.clone(), r.name.clone())).collect();
    // The element that a chain of commands started from.
    let mut start: BTreeMap<String, String> = names.keys().map(|id| (id.clone(), id.clone())).collect();
    let mut extra = Vec::new();
    for m in made {
        let id = m.element.to_string();
        if names.contains_key(&id) {
            continue;
        }
        let from: Vec<String> = m.from.iter().map(ToString::to_string).collect();
        let parent = from.first().and_then(|f| start.get(f)).cloned();
        let other = from.get(1).and_then(|f| names.get(start.get(f).unwrap_or(f)));
        let name = match (m.kind, other) {
            ("scan.field", Some(other)) => say(text, "desktop.made.field", &Args::new().with_text("name", other)),
            ("scan.alignment", Some(other)) => say(text, "desktop.made.aligned", &Args::new().with_text("name", other)),
            _ => say(text, what(m), &Args::new()),
        };
        start.insert(id.clone(), parent.clone().unwrap_or_else(|| id.clone()));
        names.insert(id.clone(), name.clone());
        extra.push(TreeRowModel {
            entity_id: id,
            parent,
            kind: m.kind.into(),
            name,
            status: ResultOutcome::NotEvaluated,
            visible: true,
        });
    }
    number(&mut extra, text);
    rows.extend(extra);
    rows
}

fn number(rows: &mut [TreeRowModel], text: &dyn UiText) {
    let place = |r: &TreeRowModel| (r.parent.clone(), r.name.clone());
    let mut seen: BTreeMap<_, (usize, usize)> = BTreeMap::new();
    for row in rows.iter() {
        seen.entry(place(row)).or_default().0 += 1;
    }
    for row in rows {
        let Some((all, at)) = seen.get_mut(&place(row)).filter(|(all, _)| *all > 1) else { continue };
        *at += 1;
        let _ = all;
        let n = UiNumber::Count(i64::try_from(*at).unwrap_or(i64::MAX));
        let args = Args::new().with_text("name", &row.name).with_ui_number("number", n);
        row.name = say(text, "desktop.made.numbered", &args);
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
