//! Where the elements of a frame come from and where they were put: the names of the files that were
//! imported (REQ-VIZ.SHELL.DOCK.WINDOW-025) and the alignments of the project (-026). No list of elements
//! has them.
use super::*;
use fid_geo_frame::Transform;

/// An alignment of the project: one element put onto another.
#[derive(Debug, Clone, PartialEq)]
pub struct Fit {
    pub id: Uuid,
    /// The command that made it, for example `align.run_bestfit@1`.
    pub command: String,
    /// What was moved, and onto what; none for an alignment that was not made from elements.
    pub measured: Option<Uuid>,
    pub reference: Option<Uuid>,
    /// The alignment that it was told to begin from.
    pub parent: Option<Uuid>,
    /// `ok`, or why a comparison would refuse it, for example `outdated` or `not_converged`.
    pub status: String,
    /// Whether it is the one that a comparison takes without being told.
    pub active: bool,
    /// Where it puts the points, in the frame of the reference; none where it is no pure movement.
    pub pose: Option<Transform>,
    /// The root mean square and the largest of the distances that were left, metres.
    pub rms_m: Option<f64>,
    pub max_abs_m: Option<f64>,
    /// It was made only to start from, or fits badly.
    pub coarse: bool,
    pub poor_fit: bool,
    /// The codes of all that the alignment says against itself.
    pub warnings: Vec<String>,
    /// Its place in the history of the project, to tell what is newer.
    pub at: usize,
}

fn text<'a>(v: &'a CValue, key: &str) -> Option<&'a str> {
    match v {
        CValue::Obj(o) => match o.get(key)? {
            CValue::Str(s) => Some(s),
            _ => None,
        },
        _ => None,
    }
}
fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

impl Fit {
    /// Whether a comparison would take it: it holds, and is a pure movement.
    pub fn is_usable(&self) -> bool {
        self.status == "ok" && matches!(self.pose, Some(Transform::Rigid(_)))
    }

    /// Reads an alignment as `align.get_alignment@1` gives it.
    pub(crate) fn read(v: &CValue, pose: Option<Transform>) -> Option<Self> {
        let run = member(v, "run");
        let (params, result) = (run.and_then(|r| member(r, "params")), run.and_then(|r| member(r, "result")));
        let element = |key: &str| params.and_then(|p| text(p, key)).and_then(|id| Uuid::parse(id).ok());
        let number = |key: &str| match result.and_then(|r| member(r, key)) {
            Some(CValue::Num(n)) if n.is_finite() => Some(*n),
            _ => None,
        };
        let is = |key: &str| member(v, key) == Some(&CValue::Bool(true));
        Some(Self {
            id: Uuid::parse(text(v, "id")?).ok()?,
            command: run.and_then(|r| text(r, "command")).unwrap_or_default().into(),
            measured: element("measured"),
            reference: element("reference"),
            parent: element("parent"),
            status: text(v, "status")?.into(),
            active: is("active"),
            pose,
            rms_m: number("rms_m"),
            max_abs_m: number("max_abs_m"),
            coarse: is("coarse"),
            poor_fit: is("poor_fit"),
            warnings: [Some(v), result]
                .into_iter()
                .flatten()
                .filter_map(|v| if let Some(CValue::Arr(all)) = member(v, "warnings") { Some(all) } else { None })
                .flatten()
                .filter_map(|w| if let CValue::Str(w) = w { Some(w.clone()) } else { None })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            at: 0,
        })
    }
}

/// The place in the history of the project of every comparison and alignment.
pub(super) fn places(view: &dyn StateView) -> BTreeMap<Uuid, usize> {
    let mut out = BTreeMap::new();
    for (at, (_, event)) in view.project_events().iter().enumerate() {
        let body = event.body();
        if let Some(CValue::Arr(made)) = member(body, "project_outputs") {
            out.extend(made.iter().filter_map(|o| Some((Uuid::parse(text(o, "element")?).ok()?, at))));
        }
        // An event of the alignments names the one that it made or changed.
        if let Some(id) = member(body, "data").and_then(|d| text(d, "entity")).and_then(|id| Uuid::parse(id).ok()) {
            // A later change of another kind does not make it newer.
            out.entry(id).or_insert(at);
        }
    }
    out
}

/// The place in the history of the project where a report was written into a file last.
pub(super) fn saved_report(view: &dyn StateView) -> Option<usize> {
    view.project_events().iter().rposition(|(_, event)| event.type_id().as_str().starts_with("report.export_"))
}

/// The unit in which each of these elements was read from its file, by its sign.
pub(super) fn units(view: &dyn StateView, imported: impl Iterator<Item = Uuid>) -> BTreeMap<Uuid, String> {
    let unit = |id: &Uuid| {
        let element = view.entity(&EntityId::new(&id.to_string()).ok()?)?;
        let digest = text(member(member(element.body, "meta")?, "provenance")?, "provenance_sha256")?;
        let record = view.entity(&EntityId::new(digest).ok()?)?;
        text(member(record.body, "provenance")?, "unit").map(str::to_string)
    };
    imported.filter_map(|id| Some((id, unit(&id)?))).collect()
}

/// The file that each element of the project was read from, by its name.
pub(super) fn files(view: &dyn StateView, namespace: Uuid) -> Result<BTreeMap<Uuid, String>, BusError> {
    let file = |id: &Uuid| match view.entity(&crate::interop::source_file_key(id).ok()?)?.body {
        CValue::Str(name) => Some(name.clone()),
        _ => None,
    };
    let mut out = BTreeMap::new();
    let mut params = CValue::Obj(BTreeMap::new());
    loop {
        let page = fid_project_cmd::query::list_result(view, &params, namespace)?;
        if let Some(CValue::Arr(rows)) = member(&page, "elements") {
            let ids = rows.iter().filter_map(|row| Uuid::parse(text(row, "id")?).ok());
            out.extend(ids.filter_map(|id| Some((id, file(&id)?))));
        }
        let Some(next) = member(&page, "next").filter(|n| **n != CValue::Null) else { return Ok(out) };
        params = CValue::Obj(BTreeMap::from([("page_token".to_string(), next.clone())]));
    }
}
