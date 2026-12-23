//! The labels of the project's views (`VIZ.OVERLAY.LABEL.MODEL`, `VIZ.OVERLAY.LABEL.LAYOUT`): which there are, what
//! they show and where they stand. The set is folded from the journal; what a label says is read anew each time.
use super::{bad, missing, obj, text, Args, Refusal, Shared, Subject};
use crate::sources::ProjectParts;
use fid_bus::{
    error::{BusError, Detail, InternalReason},
    handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
};
use fid_canon::CValue as V;
use fid_overlay::label::model::{
    self, AddLabelParams, EditLabelParams, Field, Label, LabelError, LabelEvent, LabelSet, Layout, RemoveLabelParams,
    SourceCatalog, SourceRef, Template, ViewKey, ADD_LABEL, EDIT_LABEL, LABELS_LAID_OUT, LABEL_ADDED, LABEL_EDITED,
    LABEL_REMOVED, LAYOUT_LABELS, REMOVE_LABEL, TYPE_DEVIATION_LABEL,
};
use fid_project::{uuid_v7, Uuid};
use fid_scan_cmd::{Element, Project};
use fid_types::Digest;
use fid_view::{named::Store, state::ViewState};

/// The one set of a project.
const SET: Uuid = Uuid::from_u128(0x4c61_6265_6c53_8000_8000_0000_0000_0001);

fn refused(e: LabelError) -> BusError {
    match e {
        LabelError::UnknownLabel { .. } | LabelError::NotLabelable { .. } | LabelError::AlreadyLabelled { .. } => {
            missing(&e.to_string())
        }
        e => bad(&e.to_string()),
    }
}

/// The set after all entries of this branch.
pub(super) fn of(state: &dyn StateView) -> Result<LabelSet, BusError> {
    let kinds = [LABEL_ADDED, LABEL_EDITED, LABEL_REMOVED, LABELS_LAID_OUT];
    let all: Vec<_> = state.project_events().iter().filter(|(_, e)| kinds.contains(&e.type_id().as_str())).collect();
    LabelSet::folded(SET, all.iter().map(|(_, e)| (e.type_id().as_str(), e.body()))).map_err(|(i, e)| {
        // Nothing that was typed is wrong, so this names the entry.
        let hash = all.get(i).map(|(hash, _)| Digest::from_bytes(hash.0).to_string()).unwrap_or_default();
        let what =
            format!("the journal entry {hash} of a label cannot be read: {e}. Pictures without labels still work");
        BusError::Internal(InternalReason::InvariantViolated, Detail::new(&what))
    })
}

/// What a view is called in the set: a viewport by its name, a saved view by its ID, whatever it was asked for by.
pub(super) fn key_of(store: &Store, name: &str) -> Result<ViewKey, BusError> {
    let saved = || store.views().values().find(|v| v.name == name || v.id.to_string() == name);
    let id = if store.viewports.contains_key(name) { None } else { saved().map(|v| v.id.to_string()) };
    ViewKey::new(id.unwrap_or_else(|| name.to_owned())).map_err(refused)
}

/// The digest of all that decides where a point is in the picture: a stored place counts only for the same.
/// `left` are the pixels that the text at the left takes.
pub(super) fn made_for(view: &ViewState, left: f64) -> Result<Digest, Refusal> {
    let whole = view.to_canonical_bytes().map_err(|_| Refusal(bad("InvalidView")))?;
    let V::Obj(mut whole) = fid_canon::parse(&whole).map_err(|_| Refusal(bad("InvalidView")))? else {
        return Err(Refusal(bad("InvalidView")));
    };
    whole.retain(|key, _| key == "camera" || key == "viewport");
    whole.insert("left_px".into(), V::Num(left));
    let bytes = fid_canon::to_canonical_bytes(&V::Obj(whole)).map_err(|_| Refusal(bad("InvalidView")))?;
    Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
}

/// The labels at comparisons that a label of a view can show: those that a picture draws.
struct Sources<'a>(&'a Project);
impl SourceCatalog for Sources<'_> {
    fn resolve(&self, source: &SourceRef) -> Option<(Uuid, String)> {
        let SourceRef::Id(id) = source else { return None };
        let at = self.0.label(*id)?.source;
        let is_drawn = matches!(self.0.elements.get(&at), Some(Element::Field { .. }));
        is_drawn.then(|| (*id, TYPE_DEVIATION_LABEL.to_owned()))
    }
}

struct Labels {
    shared: Shared,
    id: String,
}
impl Labels {
    fn new_id(&self) -> Result<Uuid, BusError> {
        let drawn = fid_project_cmd::lock_source(&self.shared.ids).draw_v7();
        let (ms, bits) = drawn.map_err(|e| super::storage(&format!("label id: {e}")))?;
        uuid_v7(ms, &bits).map_err(|e| super::storage(&format!("label id: {e}")))
    }
    fn snapshot(&self, state: &dyn StateView, ctx: &HandlerCtx) -> Result<crate::scan::Snapshot, HandlerError> {
        let host = self.shared.scan.as_ref().ok_or_else(|| missing("scan project not open"))?;
        host.snapshot(state, ctx.cancel())
    }

    /// The comparison as a screenshot of this view shows it, with its labels placed.
    fn picture(
        &self,
        field: Uuid,
        name: &str,
        size: Option<[u32; 2]>,
        state: &dyn StateView,
        ctx: &HandlerCtx,
    ) -> Result<(Subject, ViewState), HandlerError> {
        let store = self.shared.views(state)?;
        let looks = self.shared.named(&[name], &store)?;
        let own = looks.first().map(|v| [v.viewport.width_px, v.viewport.height_px]);
        let size = match (size, name.starts_with("fit:")) {
            (Some(size), _) => size,
            (None, false) => own.ok_or_else(|| bad("UnknownView"))?,
            (None, true) => return Err(bad("a fit: view has no size of its own: give width and height").into()),
        };
        if !size.iter().all(|v| super::shot::SIDE_PX.contains(v)) {
            return Err(bad("SizeExceedsAdapterLimit").into());
        }
        let field = field.to_string();
        let mut read = None;
        let mut subject = self.shared.subject(Some(&field), &looks, [true, true], state, ctx, &mut read)?;
        subject.find_corner(name, read.as_ref(), &|| ctx.cancel().is_cancelled())?;
        let view = self.shared.view(name, &store, std::slice::from_ref(&subject), size, false)?;
        subject.place_labels(&view, Some(&key_of(&store, name)?))?;
        Ok((subject, view))
    }

    fn add(&self, args: &Args, set: &LabelSet, state: &dyn StateView, ctx: &HandlerCtx) -> Done {
        let snapshot = self.snapshot(state, ctx)?;
        let params = AddLabelParams {
            set: id_of(args, "set")?,
            source: SourceRef::parse(args.need("source")?).map_err(refused)?,
            template: template(args)?.ok_or_else(|| bad("InvalidParams"))?,
        };
        let mut ids = fid_project_cmd::lock_source(&self.shared.ids);
        let done = model::add_label(set, &Sources(&snapshot.project), &params, SET, &mut *ids).map_err(refused)?;
        entry(&done.event, done.result.to_value())
    }

    fn edit(&self, args: &Args, set: &LabelSet, state: &dyn StateView, ctx: &HandlerCtx) -> Done {
        let label = id_of(args, "label")?.ok_or_else(|| bad("InvalidParams"))?;
        let at = match args.0.get("at") {
            None => None,
            Some(V::Arr(at)) => match at.as_slice() {
                [V::Num(x), V::Num(y)] => Some((*x, *y)),
                _ => return Err(bad("InvalidParams").into()),
            },
            Some(_) => return Err(bad("InvalidParams").into()),
        };
        let name = args.text("view")?;
        let store = self.shared.views(state)?;
        let view = name.map(|name| key_of(&store, name)).transpose()?;
        let size = match (args.count("width")?, args.count("height")?) {
            (Some(w), Some(h)) => Some([w, h]),
            (None, None) => None,
            _ => return Err(bad("width and height belong together").into()),
        };
        if size.is_some() && at.is_none() {
            return Err(bad("width and height belong to at").into());
        }
        let made_for = match (&at, name) {
            (Some(_), Some(name)) => {
                let label = set.get(label).ok_or_else(|| refused(LabelError::UnknownLabel { label }))?;
                let source = self.snapshot(state, ctx)?.project.label(label.source());
                let source = source.ok_or_else(|| missing("what the label shows is no longer in the project"))?;
                let (subject, view) = self.picture(source.source, name, size, state, ctx)?;
                Some(made_for(&view, subject.reserved([view.viewport.width_px, view.viewport.height_px]))?)
            }
            _ => None,
        };
        let pinned = args.0.contains_key("pinned").then(|| args.flag("pinned")).transpose()?;
        let params = EditLabelParams { label, template: template(args)?, pinned, view, at, made_for };
        let done = model::edit_label(set, &params).map_err(refused)?;
        entry(&done.event, done.result.to_value())
    }

    fn lay_out(&self, args: &Args, set: &LabelSet, state: &dyn StateView, ctx: &HandlerCtx) -> Done {
        if id_of(args, "set")?.is_some_and(|id| id != set.id()) {
            return Err(missing("UnknownSet").into());
        }
        let field = id_of(args, "field")?.ok_or_else(|| bad("InvalidParams"))?;
        let name = args.need("view")?;
        let key = key_of(&self.shared.views(state)?, name)?;
        let size = [args.size("width")?, args.size("height")?];
        let (subject, view) = self.picture(field, name, Some(size), state, ctx)?;
        let labels = subject.labels.as_ref().ok_or_else(|| bad("labels"))?;
        let (places, unplaced) = labels.places(&view);
        let (mut added, mut elsewhere, mut moved) = (Vec::new(), Vec::new(), 0u32);
        let mut all = Vec::new();
        for (source, at) in places.into_iter().map(|(id, at)| (id, Some(at))).chain(unplaced.map(|id| (id, None))) {
            let label = match set.of_source(source) {
                Some(_) if labels.is_moved(source) => {
                    moved += 1;
                    continue;
                }
                // A place that a person chose for another camera stays with that camera.
                Some(label) if label.keeps_place_in(&key) => {
                    elsewhere.push(label.id());
                    continue;
                }
                Some(label) => label.id(),
                None => {
                    let value = Template::new(vec![Field::Deviation]).map_err(refused)?;
                    let label = Label::new(self.new_id()?, source, value);
                    let id = label.id();
                    added.push(label);
                    id
                }
            };
            all.push((label, at));
        }
        let layout = Layout {
            view: key,
            made_for: made_for(&view, subject.reserved(size))?,
            laid_out: labels.basis().ok_or_else(|| bad("labels"))?,
            added,
            placed: all.iter().filter_map(|(id, at)| Some((*id, (*at)?))).collect(),
            hidden: all.iter().filter(|(_, at)| at.is_none()).map(|(id, _)| *id).collect(),
        };
        let mut after = set.clone();
        after.lay_out(&layout).map_err(refused)?;
        let digest = after.digest().map_err(refused)?;
        let ids = |all: &mut dyn Iterator<Item = Uuid>| V::Arr(all.map(|id| text(&id.to_string())).collect());
        let result = obj([
            ("added", ids(&mut layout.added.iter().map(Label::id))),
            ("elsewhere", ids(&mut elsewhere.iter().copied())),
            ("hidden", ids(&mut layout.hidden.iter().copied())),
            ("label_set_digest", text(digest.as_str())),
            ("moved", V::Num(moved.into())),
            ("placed", V::Num(layout.placed.len() as f64)),
            ("set", text(&set.id().to_string())),
        ]);
        let body = layout.body(set.id(), digest, size);
        Ok((vec![Event::new(EventType::new(LABELS_LAID_OUT)?, body)], Some(result)))
    }
}
type Done = Result<(Vec<Event>, Option<V>), HandlerError>;

fn entry(event: &LabelEvent, result: V) -> Done {
    Ok((vec![Event::new(EventType::new(event.event_type)?, event.body())], Some(result)))
}
fn id_of(args: &Args, key: &str) -> Result<Option<Uuid>, BusError> {
    args.text(key)?.map(|id| Uuid::parse(id).map_err(|_| bad(&format!("{key} must be an ID")))).transpose()
}
fn template(args: &Args) -> Result<Option<Template>, BusError> {
    let Some(given) = args.0.get("template") else { return Ok(None) };
    let V::Arr(names) = given else { return Err(bad("InvalidParams")) };
    let field = |v: &V| if let V::Str(name) = v { Field::from_wire(name) } else { None };
    let fields = names.iter().map(field).collect::<Option<Vec<_>>>().ok_or_else(|| bad("BadTemplate"))?;
    Template::new(fields).map(Some).map_err(refused)
}

impl Handler for Labels {
    fn run(&self, state: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(state, p, ctx).map(|(events, _)| events)
    }
    fn run_with_result(&self, state: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Done {
        let args = Args::of(p.value())?;
        let set = of(state)?;
        match self.id.as_str() {
            ADD_LABEL => self.add(&args, &set, state, ctx),
            EDIT_LABEL => self.edit(&args, &set, state, ctx),
            REMOVE_LABEL => {
                let label = id_of(&args, "label")?.ok_or_else(|| bad("InvalidParams"))?;
                let done = model::remove_label(&set, &RemoveLabelParams { label }).map_err(refused)?;
                entry(&done.event, done.result.to_value())
            }
            LAYOUT_LABELS => self.lay_out(&args, &set, state, ctx),
            _ => Err(bad("InvalidParams").into()),
        }
    }
}

pub(super) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in model::command_defs().map_err(|_| bad("label declarations"))? {
        let id = def.id.to_string();
        let shared = Shared::new(parts, format!("{id}@{}", def.major));
        set.register(def, Box::new(Labels { shared, id }))?;
    }
    Ok(())
}
