//! Resolve report styles and PPAP forms from the same ordered events used by
//! CLI, MCP and undo. Replaying must consume exactly the recorded observations.
use super::*;
use fid_report::{
    blocks::{table::TableBlockKind, text::*},
    fmt::ValueText,
    style::ovr::Styles,
};
use fid_report_forms::layout::LayoutError;

struct Book {
    kinds: doc::KindRegistry,
    builtins: ver::BuiltinRegistry,
    backend: ver::MemoryTemplateBackend,
    styles: BTreeMap<doc::ReportId, Styles>,
    active: Option<doc::ReportId>,
}
fn report_id(value: &str) -> Result<doc::ReportId, BusError> {
    let id = Uuid::parse(value).map_err(invalid)?;
    doc::ReportId::new(id).ok_or_else(|| bad("invalid report"))
}
impl Book {
    fn new(project: Uuid) -> Result<Self, BusError> {
        let mut kinds = doc::KindRegistry::new();
        kinds.register(Box::new(TextBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(ImageBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(HeaderBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(FooterBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(TableBlockKind)).map_err(invalid)?;
        Ok(Self {
            kinds,
            builtins: ver::BuiltinRegistry::with_starters().map_err(invalid)?,
            backend: ver::MemoryTemplateBackend::new(project),
            styles: BTreeMap::new(),
            active: None,
        })
    }
    /// The reports as the events at the head of `view` made them.
    fn at(view: &dyn StateView, project: Uuid) -> Result<Self, BusError> {
        let mut book = Self::new(project)?;
        for old in history(view, "report") {
            let old = old?;
            let mut ids = replay(old)?;
            let value = book.apply(
                text(old, "command").ok_or_else(|| bad("missing command"))?,
                field(old, "params")?,
                &mut ids,
            )?;
            verify(old, &value, &ids)?;
        }
        Ok(book)
    }
    fn apply(&mut self, cmd: &str, params: &V, ids: &mut dyn ObservationSource) -> Result<V, BusError> {
        let result = match cmd {
            doc::CREATE_REPORT
            | doc::ADD_PAGE
            | doc::ADD_BLOCK
            | doc::REMOVE_PAGE
            | doc::REMOVE_BLOCK
            | doc::SHOW_REPORT => {
                doc::execute(cmd, params, &mut self.backend, &self.kinds, ids).map_err(|e| refused(cmd, params, &e))?
            }
            ver::SAVE_TEMPLATE | ver::APPLY_TEMPLATE | ver::SHOW_TEMPLATE | ver::LIST_TEMPLATE => {
                // The report's stored template or a built-in can be replayed without
                // external authority. Never grant a replay access to the file system.
                let env = ver::Env {
                    kinds: &self.kinds,
                    builtins: &self.builtins,
                    roots: &fid_io_reg::RootSet::new(),
                    principal: fid_io_reg::Principal::Script,
                };
                ver::execute(cmd, params, &mut self.backend, &env, ids).map_err(invalid)?
            }
            _ => {
                let id = text(params, "report")
                    .map(report_id)
                    .transpose()?
                    .or(self.active)
                    .ok_or_else(|| bad("no active report"))?;
                let report = self
                    .backend
                    .stored(&id)
                    .ok_or_else(|| bad("report not found"))?
                    .open(&id, &self.kinds)
                    .map_err(invalid)?;
                let styles = match self.styles.entry(id) {
                    std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(Styles::for_report(&self.backend, &report).map_err(invalid)?)
                    }
                };
                styles.sync_blocks(&report);
                style::commands::execute(cmd, params, &report, styles, &mut self.backend, &self.builtins)
                    .map_err(invalid)?
            }
        };
        if let Some(raw) = text(&result, "report_id").or_else(|| text(params, "report")) {
            self.active = Some(report_id(raw)?)
        }
        Ok(result)
    }
}
/// The documents of the reports at the head of `view`, and the kinds of their blocks.
pub(crate) fn documents(
    view: &dyn StateView,
    project: Uuid,
) -> Result<(ver::MemoryTemplateBackend, doc::KindRegistry), BusError> {
    Book::at(view, project).map(|book| (book.backend, book.kinds))
}
/// The refusal of a report command, with what the caller can do about it.
fn refused(cmd: &str, params: &V, e: &doc::ReportError) -> BusError {
    use fid_report::blocks::examples;
    let example = text(params, "kind").and_then(examples::of).filter(|_| cmd == doc::ADD_BLOCK);
    let hint = match (e, example) {
        (doc::ReportError::NotFound(id), _) => {
            return bad(&format!(
                "{}: the open project has no report, page or block {id} where this call names it",
                e.code()
            ))
        }
        (doc::ReportError::UnknownBlockKind(_), _) => format!("; the kinds are {}", examples::kinds()),
        (doc::ReportError::PageNotEmpty(_), _) => "; it holds blocks, and `force` removes them with it".to_owned(),
        (_, Some(e)) => format!(". A {} block is {}. For example {}", e.kind, e.what, e.payload),
        _ => String::new(),
    };
    bad(&format!("{}{hint}", escaped(&e.to_string())))
}
/// The parameters of `report.create_report@1` without the project, after a check that it is the open one. A
/// person knows its ID from `project.create_project@1`, which is not the namespace that the reports are under.
fn of_open_project(a: &Adapter, args: &V) -> Result<V, BusError> {
    let V::Obj(args) = args else { return Err(bad("the parameters are not an object")) };
    let mut args = args.clone();
    if let Some(V::Str(id)) = args.remove("project") {
        let is = |own: Uuid| own.to_string() == id;
        let own = a.scan.as_ref().and_then(|s| s.identity().ok()).map(|i| i.project());
        if !is(a.namespace) && !own.is_some_and(is) {
            let own = own.unwrap_or(a.namespace);
            return Err(bad(&format!(
                "report.not_found: {id} is not the open project, which is {own}; leave `project` out"
            )));
        }
    }
    Ok(V::Obj(args))
}
pub(super) fn dispatch(a: &Adapter, view: &dyn StateView, args: &V, _: &HandlerCtx, _: bool) -> Reply {
    let cmd = a.command.as_str();
    let open = (cmd == doc::CREATE_REPORT).then(|| of_open_project(a, args)).transpose()?;
    let args = open.as_ref().unwrap_or(args);
    let mut book = Book::at(view, a.namespace)?;
    let mut ids = Recording::new(SystemSource);
    let result = book.apply(cmd, args, &mut ids)?;
    let events = if matches!(cmd, doc::SHOW_REPORT | ver::SHOW_TEMPLATE | ver::LIST_TEMPLATE | "report.show_style@1")
        || matches!(field(args, "dry_run"), Ok(V::Bool(true)))
    {
        Vec::new()
    } else {
        let name = if cmd.ends_with("_style@1") { "ProjectOperation" } else { cmd };
        vec![event(name, "report", record(cmd, args, &result, ids.observations()))?]
    };
    Ok((events, result))
}

struct NoFormatter;
impl FormNumericFormatter for NoFormatter {
    fn format_result(&self, _: &Uuid) -> Result<ValueText, LayoutError> {
        Err(LayoutError::FormatterFailed("missing source record".into()))
    }
}
pub(super) fn form(a: &Adapter, view: &dyn StateView, args: &V, _: &HandlerCtx, _: bool) -> Reply {
    let mut store = ppap::Store::default();
    let snapshot = &a.inputs.forms;
    let formatter: &dyn FormNumericFormatter = match a.inputs.formatter.as_deref() {
        Some(f) => f,
        None => &NoFormatter,
    };
    for old in history(view, "ppap") {
        let old = old?;
        let mut ids = replay(old)?;
        let head = text(old, "head").ok_or_else(|| bad("bad form head"))?.parse().map_err(invalid)?;
        let value = store
            .execute(
                text(old, "command").ok_or_else(|| bad("missing command"))?,
                field(old, "params")?,
                snapshot,
                head,
                formatter,
                &mut ids,
            )
            .map_err(|e| bad(e.code()))?;
        verify(old, &value, &ids)?;
    }
    let mut ids = Recording::new(SystemSource);
    // Result positions count verified journal entries. Report events alone
    // skip intervening measurements and project operations.
    let wanted = view.head();
    let mut position = (wanted == fid_journal::GENESIS_PREV).then_some(0);
    if position.is_none() {
        a.entries.visit(&mut |entry| {
            if entry.header.hash == wanted {
                position = Some(entry.header.seq)
            }
            Ok(())
        })?;
    }
    let head = position.ok_or_else(|| bad("missing report head"))?;
    let cmd = a.command.as_str();
    let result = store.execute(cmd, args, snapshot, head, formatter, &mut ids).map_err(|e| bad(e.code()))?;
    let events = if cmd == ppap::GENERATE {
        vec![]
    } else {
        let mut entry = record(cmd, args, &result, ids.observations());
        if let V::Obj(m) = &mut entry {
            m.insert("head".into(), V::Str(head.to_string()));
        }
        vec![event("ProjectOperation", "ppap", entry)?]
    };
    Ok((events, result))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_report::blocks::examples;

    fn project() -> Uuid {
        Uuid::parse("01a29daa-754f-4c16-a2c5-1197a9ae898b").unwrap()
    }

    /// A kind that is registered without an example fails here.
    #[test]
    fn every_registered_kind_has_an_example() {
        let book = Book::new(project()).unwrap();
        let kinds: Vec<_> = book.kinds.ids().map(|k| k.as_str().to_owned()).collect();
        assert_eq!(kinds, examples::EXAMPLES.map(|e| e.kind));
    }

    /// The journal of an older project has the parameters of a report with the project in them.
    #[test]
    fn an_older_event_with_the_project_gives_the_same_report() {
        let title = ("title", V::Str("R".into()));
        let named = obj([title.clone(), ("project", V::Str(project().to_string()))]);
        let mut ids = Recording::new(SystemSource);
        let made = Book::new(project()).unwrap().apply(doc::CREATE_REPORT, &obj([title]), &mut ids).unwrap();
        let mut again = ReplaySource::new(ids.observations().to_vec());
        let old = Book::new(project()).unwrap().apply(doc::CREATE_REPORT, &named, &mut again).unwrap();
        assert_eq!(old, made);
    }
}
