//! Page setup and block placement of reports (`fid_report::layout`) on the open project.
//!
//! Both are kept beside the report document and not in it. The document comes from the report
//! history as the report commands rebuild it, and this module changes nothing of it. Each event
//! holds the whole page setup or all frames of its report after the command, with their digest, so the
//! last event of a report is its state and a later change of the document cannot break the reading.
//!
//! A move to another page does change the document. Whoever rebuilds the documents takes it from the event
//! of the move, between the report commands before and after it ([`page_move`]).
//!
//! **Not here yet.** The content of view, chart and drawing blocks cannot be set: no file of a report can
//! show such a block.

use fid_bus::error::BusError;
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_canon::CValue;
use fid_project::{SystemSource, Uuid};
use fid_registry::{CommandDef, DefError};
use fid_report::doc::{BlockId, KindRegistry, PageId, ReportBackend, ReportError, ReportEvent, ReportId, StoredReport};
use fid_report::layout::edit::{self, EditBackend, EditEvent, ALIGN, GROUP, ORDER, SET_BREAK};
use fid_report::layout::flow::BreakRule;
use fid_report::layout::frame::{
    self, BlockFrame, FrameBackend, FrameEvent, GridPitch, ReportFrames, MOVE_BLOCK_LAYOUT,
};
use fid_report::layout::page::{
    self, LayoutBackend, LayoutError, LayoutEvent, PageLayout, ReportLayout, SET_PAGE_LAYOUT,
};
use fid_report::tmpl::ver::MemoryTemplateBackend;
use std::collections::BTreeMap;

use crate::sources::ProjectParts;
use crate::uncertainty::{failed, invalid, not_now, unknown};

/// The events of this module, in the list of project operations.
pub(crate) const EVENTS: [&str; 6] = [ALIGN, GROUP, MOVE_BLOCK_LAYOUT, ORDER, SET_BREAK, SET_PAGE_LAYOUT];

const CONTENT: &str = "the content of view, chart and drawing blocks cannot be set yet: no file of a report can show \
                       such a block";

type Fields = BTreeMap<String, CValue>;

fn refused(e: &LayoutError) -> BusError {
    match e.code() {
        "report.not_found" => unknown(e),
        "report.store_invalid" => failed(e),
        _ => invalid(e),
    }
}

fn stored(what: &str) -> BusError {
    failed(format!("a stored page layout cannot be read: {what}"))
}

fn fields<'a>(v: Option<&'a CValue>, what: &str) -> Result<&'a Fields, BusError> {
    match v {
        Some(CValue::Obj(o)) => Ok(o),
        _ => Err(stored(what)),
    }
}

fn uuid(text: &str) -> Result<Uuid, BusError> {
    Uuid::parse(text).map_err(|_| stored("ID"))
}

fn block(text: &str) -> Result<BlockId, BusError> {
    BlockId::new(uuid(text)?).ok_or_else(|| stored("block"))
}

fn blocks<C: FromIterator<BlockId>>(v: &CValue) -> Result<C, BusError> {
    let CValue::Arr(ids) = v else { return Err(stored("blocks")) };
    let one = |id: &CValue| match id {
        CValue::Str(id) => block(id),
        _ => Err(stored("block")),
    };
    ids.iter().map(one).collect()
}

fn page_id(text: &str) -> Result<PageId, BusError> {
    PageId::new(uuid(text)?).ok_or_else(|| stored("page"))
}

fn read_layout(v: &CValue) -> Result<ReportLayout, BusError> {
    let layout = |v: &CValue| PageLayout::from_value(v).map_err(|e| stored(&e.to_string()));
    let whole = fields(Some(v), "page setup")?;
    let mut read = ReportLayout {
        default_layout: layout(whole.get("default").unwrap_or(&CValue::Null))?,
        overrides: BTreeMap::new(),
    };
    for (id, v) in fields(whole.get("overrides"), "pages")? {
        read.overrides.insert(page_id(id)?, layout(v)?);
    }
    Ok(read)
}

fn read_frames(v: &CValue) -> Result<ReportFrames, BusError> {
    let mut read = ReportFrames::default();
    for (key, v) in fields(Some(v), "frames")? {
        match key.as_str() {
            "groups" => {
                for (id, members) in fields(Some(v), "groups")? {
                    read.groups.insert(uuid(id)?, blocks(members)?);
                }
            }
            "z_order" => {
                for (id, order) in fields(Some(v), "order")? {
                    read.z_order.insert(page_id(id)?, blocks(order)?);
                }
            }
            "breaks" => {
                for (id, rule) in fields(Some(v), "breaks")? {
                    let rule = BreakRule::from_value(rule).map_err(|e| stored(&e.to_string()))?;
                    read.breaks.insert(block(id)?, rule);
                }
            }
            id => {
                let frame = BlockFrame::from_value(v).map_err(|e| stored(&e.to_string()))?;
                read.frames.insert(block(id)?, frame);
            }
        }
    }
    Ok(read)
}

/// The reports at the head of a call with their page setups and frames, and the event of the command.
struct State {
    documents: MemoryTemplateBackend,
    layouts: BTreeMap<ReportId, ReportLayout>,
    frames: BTreeMap<ReportId, ReportFrames>,
    event: Option<(String, CValue)>,
}

impl State {
    fn read(view: &dyn StateView, documents: MemoryTemplateBackend) -> Result<State, BusError> {
        let (mut layouts, mut frames) = (BTreeMap::new(), BTreeMap::new());
        for (_, event) in view.project_events() {
            let kind = event.type_id().as_str();
            if !EVENTS.contains(&kind) {
                continue;
            }
            let body = fields(Some(event.body()), "event")?;
            let Some(CValue::Str(id)) = body.get("report") else { return Err(stored("report")) };
            let id = ReportId::new(uuid(id)?).ok_or_else(|| stored("report"))?;
            let state = body.get("state").unwrap_or(&CValue::Null);
            let digest = if kind == SET_PAGE_LAYOUT {
                let layout = read_layout(state)?;
                let digest = layout.digest();
                layouts.insert(id, layout);
                digest
            } else {
                let all = read_frames(state)?;
                let digest = all.digest();
                frames.insert(id, all);
                digest
            };
            let digest = digest.map_err(|e| stored(&e.to_string()))?;
            if !matches!(body.get("digest"), Some(CValue::Str(d)) if d == digest.as_str()) {
                return Err(stored("its digest is another"));
            }
        }
        Ok(State { documents, layouts, frames, event: None })
    }

    /// `state` is the whole state of `report` after the command, `change` the event of the library.
    fn keep(&mut self, kind: &str, report: &ReportId, state: CValue, digest: &str, change: CValue) {
        let body = BTreeMap::from([
            ("change".to_owned(), change),
            ("digest".to_owned(), CValue::Str(digest.to_owned())),
            ("report".to_owned(), CValue::Str(report.uuid().to_string())),
            ("state".to_owned(), state),
        ]);
        self.event = Some((kind.to_owned(), CValue::Obj(body)));
    }
}

impl ReportBackend for State {
    fn project(&self) -> Uuid {
        self.documents.project()
    }
    fn load(&self, id: &ReportId) -> Result<Option<StoredReport>, ReportError> {
        self.documents.load(id)
    }
    fn commit(&mut self, id: &ReportId, _: StoredReport, _: ReportEvent) -> Result<(), ReportError> {
        // No command of this module changes a document.
        Err(ReportError::NotFound(id.uuid()))
    }
}

impl LayoutBackend for State {
    fn load_layout(&self, report: &ReportId) -> Result<Option<ReportLayout>, LayoutError> {
        Ok(self.layouts.get(report).cloned())
    }
    fn commit_layout(&mut self, id: &ReportId, layout: ReportLayout, event: LayoutEvent) -> Result<(), LayoutError> {
        self.keep(SET_PAGE_LAYOUT, id, layout.to_value(), layout.digest()?.as_str(), event.to_value());
        Ok(())
    }
}

impl FrameBackend for State {
    fn load_frames(&self, report: &ReportId) -> Result<Option<ReportFrames>, LayoutError> {
        Ok(self.frames.get(report).cloned())
    }
    fn commit_frames(
        &mut self,
        id: &ReportId,
        _: Option<StoredReport>,
        frames: ReportFrames,
        event: FrameEvent,
    ) -> Result<(), LayoutError> {
        // The document is rebuilt from the event, which has the page.
        self.keep(MOVE_BLOCK_LAYOUT, id, frames.to_value(), frames.digest()?.as_str(), event.to_value());
        Ok(())
    }
}

impl EditBackend for State {
    fn commit_edit(&mut self, frames: ReportFrames, event: EditEvent) -> Result<(), LayoutError> {
        let digest = frames.digest()?;
        self.keep(&event.command, &event.report, frames.to_value(), digest.as_str(), event.to_value());
        Ok(())
    }
}

/// The report that a layout event changed, and the move to another page if it was one.
pub(crate) fn page_move(event: &Event) -> Result<Option<(ReportId, Option<FrameEvent>)>, BusError> {
    let kind = event.type_id().as_str();
    if !EVENTS.contains(&kind) {
        return Ok(None);
    }
    let body = fields(Some(event.body()), "event")?;
    let Some(CValue::Str(id)) = body.get("report") else { return Err(stored("report")) };
    let report = ReportId::new(uuid(id)?).ok_or_else(|| stored("report"))?;
    if kind != MOVE_BLOCK_LAYOUT {
        return Ok(Some((report, None)));
    }
    let change = FrameEvent::from_value(body.get("change").unwrap_or(&CValue::Null)).map_err(|e| refused(&e))?;
    if change.report != report {
        return Err(stored("its report is another"));
    }
    Ok(Some((report, Some(change).filter(|c| c.page != c.from_page))))
}

/// The page setup of `report` and the positions of its blocks at the head of `view`.
pub(crate) fn of(
    view: &dyn StateView,
    documents: MemoryTemplateBackend,
    report: &ReportId,
) -> Result<(ReportLayout, ReportFrames), BusError> {
    let mut state = State::read(view, documents)?;
    Ok((state.layouts.remove(report).unwrap_or_default(), state.frames.remove(report).unwrap_or_default()))
}

struct Adapter {
    command: String,
    project: Uuid,
}

impl Adapter {
    fn execute(
        &self,
        state: &mut State,
        kinds: &KindRegistry,
        params: &CValue,
        dry: bool,
    ) -> Result<CValue, LayoutError> {
        match self.command.as_str() {
            MOVE_BLOCK_LAYOUT => frame::execute(MOVE_BLOCK_LAYOUT, params, state, kinds, &Ok(GridPitch::default())),
            command @ (ALIGN | GROUP | ORDER | SET_BREAK) => {
                edit::execute(state, kinds, &mut SystemSource, command, params, dry)
            }
            command => page::execute(command, params, state, kinds),
        }
    }
}

impl Handler for Adapter {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(failed("page layout commands require the extended bus").into())
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        _: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let book = crate::inspection::book(self.project, view)?;
        let (documents, kinds) = (book.backend, book.kinds);
        let mut state = State::read(view, documents)?;
        let result = self.execute(&mut state, &kinds, params.value(), caps.dry_run()).map_err(|e| refused(&e))?;
        let mut events = Vec::new();
        if let Some((kind, body)) = state.event {
            events.push(Event::new(EventType::new(&kind)?, body));
        }
        Ok(HandlerOutcome::with_result(events, Some(result)))
    }
}

/// The commands on the content of a block ([`CONTENT`]).
struct Waits;
impl Handler for Waits {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(not_now(CONTENT).into())
    }
}

fn all(parts: [Result<Vec<CommandDef>, DefError>; 3]) -> Result<Vec<CommandDef>, BusError> {
    let parts = parts.into_iter().collect::<Result<Vec<_>, _>>().map_err(failed)?;
    Ok(parts.into_iter().flatten().collect())
}

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in all([page::command_defs(), frame::command_defs(), edit::command_defs()])? {
        let command = format!("{}@{}", def.id, def.major);
        set.register(def, Box::new(Adapter { command, project: parts.project }))?;
    }
    use fid_report::{balloon, blocks};
    for def in all([blocks::view::command_defs(), blocks::chart::command_defs(), balloon::block::command_defs()])? {
        set.register(def, Box::new(Waits))?;
    }
    Ok(())
}
