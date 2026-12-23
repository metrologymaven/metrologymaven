//! The panel `viz.details` (D-069): what the selected element is and how it was made, with the
//! identifiers that the other panels leave out, and the provenance of the open project.
use crate::names::{kind, say};
use crate::paint::LINES;
use crate::session::lock;
use crate::DesktopError;
use fid_canon::CValue;
use fid_compose::Made;
use fid_shell::{
    Args, DockArea, ElementState, MessageId, PanelDecl, PanelId, PanelUi, StatusBar, TreeRowModel, UiNumber,
    UiStyleToken,
};
use std::sync::{Arc, Mutex};

pub const DETAILS_PANEL_ID: &str = "viz.details";

/// The one selected element.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Selected {
    pub row: TreeRowModel,
    /// What the tree calls it.
    pub label: String,
    /// The file that it was read from.
    pub file: Option<String>,
    /// What an alignment came to, in words.
    pub fit: Option<String>,
    /// Whether it has a result; none for what a scan command made, which the project does not
    /// follow.
    pub state: Option<ElementState>,
    pub made: Option<Made>,
    /// The name of the command that made it.
    pub made_by: Option<String>,
    /// The names of what it was made from.
    pub from: Vec<String>,
    /// What a reader must know before trusting it: the message of the line and its value.
    pub caveats: Vec<(&'static str, String)>,
    pub extent: Option<Extent>,
}

/// How large an element is and what it consists of, as far as it is known.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Extent {
    /// Along x, y and z.
    pub size_m: [f64; 3],
    pub points: Option<usize>,
    pub triangles: Option<usize>,
}

impl Extent {
    /// The size of what is drawn; none without a point.
    pub(crate) fn of(
        at: impl Iterator<Item = [f64; 3]>,
        points: Option<usize>,
        triangles: Option<usize>,
    ) -> Option<Self> {
        let first = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        let [lo, hi] = at.fold(first, |[mut lo, mut hi], p| {
            lo.iter_mut().zip(p).for_each(|(l, v)| *l = l.min(v));
            hi.iter_mut().zip(p).for_each(|(h, v)| *h = h.max(v));
            [lo, hi]
        });
        let [[a, b, c], [x, y, z]] = [lo, hi];
        let size = [x - a, y - b, z - c];
        size.iter().all(|s| s.is_finite()).then_some(Self { size_m: size, points, triangles })
    }
}

/// A length to get an idea of the size: four digits, and no result.
pub(crate) fn about_mm(m: f64) -> String {
    let mm = m * 1000.;
    let digits = (3. - mm.abs().max(1e-3).log10().floor()).clamp(0., 3.) as usize;
    let text = format!("{mm:.digits$}");
    match text.split_once('.') {
        Some((whole, part)) if part.trim_end_matches('0').is_empty() => whole.to_string(),
        Some((whole, part)) => format!("{whole}.{}", part.trim_end_matches('0')),
        None => text,
    }
}

/// What the panel shows.
#[derive(Debug, Clone, Default)]
pub(crate) struct Shown {
    pub selected: Option<Selected>,
    /// The last answer of a command: its name and the whole of it.
    pub answer: Option<(String, String)>,
    /// The selected element can be removed.
    pub removable: bool,
    /// Whether the identifiers are on show, which nobody needs but whoever helps.
    pub support_open: bool,
}

/// The most lines of an answer that the panel holds.
const MAX_ANSWER_LINES: usize = 500;

/// The name of a part of an answer, in words.
fn named(key: &str) -> String {
    crate::plain::plain(&key.replace('_', " "), &|_| None)
}

/// What an answer says, on one line: its values without the identifiers, which say nothing to a person, and
/// the lists by their length.
pub(crate) fn brief(v: &CValue) -> String {
    let is_code = |s: &str| s.starts_with("sha256:") || s.parse::<fid_uuid::Uuid>().is_ok();
    let one = |v: &CValue| match v {
        CValue::Null => None,
        CValue::Str(s) if s.is_empty() || is_code(s) => None,
        CValue::Str(s) => Some(s.clone()),
        CValue::Bool(b) => Some(if *b { "yes" } else { "no" }.to_string()),
        CValue::Arr(all) => Some(all.len().to_string()),
        CValue::Obj(_) => None,
        other => fid_canon::to_canonical_bytes(other).ok().map(|b| String::from_utf8_lossy(&b).into_owned()),
    };
    match v {
        CValue::Obj(o) => {
            o.iter().filter_map(|(k, v)| Some(format!("{}: {}", named(k), one(v)?))).collect::<Vec<_>>().join(", ")
        }
        other => one(other).unwrap_or_default(),
    }
}

/// A result as indented lines, for reading, and whether some of it was left out.
pub(crate) fn written(v: &CValue) -> (String, bool) {
    fn put(v: &CValue, name: &str, depth: usize, out: &mut Vec<String>) {
        // One more than are shown says that there are more.
        if out.len() > MAX_ANSWER_LINES {
            return;
        }
        let lead = format!("{}{name}", "    ".repeat(depth.min(16)));
        match v {
            CValue::Obj(o) if !o.is_empty() => {
                out.push(format!("{lead}:"));
                o.iter().for_each(|(k, v)| put(v, &named(k), depth + 1, out));
            }
            CValue::Arr(a) if !a.is_empty() => {
                out.push(format!("{lead}: {}", a.len()));
                a.iter().enumerate().for_each(|(i, v)| put(v, &format!("{}", i + 1), depth + 1, out));
            }
            CValue::Str(s) => out.push(format!("{lead}: {s}")),
            other => {
                let text = fid_canon::to_canonical_bytes(other).unwrap_or_default();
                out.push(format!("{lead}: {}", String::from_utf8_lossy(&text)));
            }
        }
    }
    let mut out = Vec::new();
    match v {
        CValue::Obj(o) => o.iter().for_each(|(k, v)| put(v, &named(k), 0, &mut out)),
        other => put(other, "result", 0, &mut out),
    }
    let left_out = out.len() > MAX_ANSWER_LINES;
    if left_out {
        out.truncate(MAX_ANSWER_LINES);
        out.push("...".into());
    }
    (out.join("\n"), left_out)
}

pub(crate) fn panel(shown: Arc<Mutex<Shown>>, status: Arc<Mutex<StatusBar>>) -> Result<PanelDecl, DesktopError> {
    let id = |id: &str| MessageId::parse(id);
    let (title, none, project) =
        (id("desktop.details.title")?, id("desktop.details.none")?, id("desktop.details.project")?);
    let remove = id("desktop.remove.ask")?;
    let (support, hide) = (id("desktop.details.support")?, id("desktop.start.support_hide")?);
    Ok(PanelDecl {
        id: PanelId::parse(DETAILS_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title: title.clone(),
        default_area: DockArea::Bottom,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            ui.heading("title", title.clone(), None);
            let shown = lock(&shown);
            match &shown.selected {
                // One list, so that Tab leads here and the arrow keys then scroll the panel.
                Some(selected) => {
                    ui.ax_list("element", title.clone(), LINES, |ui| element(ui, selected, shown.support_open))
                }
                None => ui.ax_list("element", title.clone(), LINES, |ui| {
                    ui.text("none", none.clone(), UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
                }),
            }
            if shown.removable {
                ui.button("remove", remove.clone(), None, "enabled");
            }
            if let Some((name, whole)) = &shown.answer {
                let title = say(ui.ui_text(), "desktop.details.answer", &Args::new().with_text("name", name));
                ui.heading("answer", fid_shell::UntrustedText::from_content(&title), None);
                for (i, line) in whole.lines().enumerate() {
                    let line = fid_shell::UntrustedText::from_content(line);
                    ui.text(&format!("answer_{i}"), line, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
                }
            }
            ui.heading("project", project.clone(), None);
            ui.button("support", if shown.support_open { hide.clone() } else { support.clone() }, None, "enabled");
            if shown.support_open {
                lock(&status).render_ui(ui);
            }
        }),
    })
}

fn element(ui: &mut PanelUi, selected: &Selected, support: bool) {
    let type_name = say(ui.ui_text(), kind(&selected.row.kind), &Args::new());
    // The stored name first: a label of the tree is no name.
    let mut lines = Vec::new();
    if !selected.row.name.is_empty() {
        lines.push(("name", selected.row.name.clone()));
    }
    if selected.label != selected.row.name && selected.file.as_ref() != Some(&selected.label) {
        lines.push(("shown_as", selected.label.clone()));
    }
    lines.extend(selected.file.iter().map(|file| ("file", file.clone())));
    lines.extend(selected.fit.iter().map(|fit| ("fit", fit.clone())));
    // First what must be read before the colours are trusted.
    lines.extend(selected.caveats.iter().cloned());
    lines.push(("type", type_name));
    if let Some(extent) = &selected.extent {
        lines.push(("size", extent.size_m.map(about_mm).join(" x ")));
        let number = |n: usize| ui.ui_text().format_ui_number(UiNumber::Count(i64::try_from(n).unwrap_or(i64::MAX)));
        lines.extend(extent.points.map(|n| ("points", number(n))));
        lines.extend(extent.triangles.map(|n| ("triangles", number(n))));
    }
    let state = match selected.state {
        Some(ElementState::Current) => Some("current"),
        Some(ElementState::NotComputed) => Some("not_computed"),
        Some(ElementState::Outdated) => Some("outdated"),
        Some(ElementState::Failed) => Some("failed"),
        None => (selected.made.is_some()).then_some("not_followed"),
    };
    if let Some(state) = state {
        lines.push(("state", say(ui.ui_text(), &format!("desktop.state.{state}"), &Args::new())));
    }
    if let Some(made) = &selected.made {
        lines.extend(selected.made_by.iter().map(|name| ("made_by", name.clone())));
        if support {
            lines.push(("command", made.command.clone()));
        }
        if !selected.from.is_empty() {
            lines.push(("from", selected.from.join(", ")));
        }
    }
    if support {
        lines.push(("id", selected.row.entity_id.clone()));
    }
    for (key, value) in lines {
        let line = say(ui.ui_text(), &format!("desktop.details.{key}"), &Args::new().with_text("value", value));
        let line = fid_shell::UntrustedText::from_content(&line);
        ui.text(key, line, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
    }
}
