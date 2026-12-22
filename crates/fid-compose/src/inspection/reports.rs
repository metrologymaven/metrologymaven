//! Resolve report styles and PPAP forms from the same ordered events used by
//! CLI, MCP and undo. Replaying must consume exactly the recorded observations.
use super::*;
use fid_report::{
    blocks::{table::TableBlockKind, text::*},
    fmt::ValueText,
    layout::frame,
    style::ovr::Styles,
    tmpl::starter,
};
use fid_report_forms::layout::LayoutError;

pub(crate) struct Book {
    pub(crate) kinds: doc::KindRegistry,
    pub(crate) builtins: ver::BuiltinRegistry,
    pub(crate) backend: ver::MemoryTemplateBackend,
    styles: BTreeMap<doc::ReportId, Styles>,
    active: Option<doc::ReportId>,
}
fn report_id(value: &str) -> Result<doc::ReportId, BusError> {
    let id = Uuid::parse(value).map_err(invalid)?;
    doc::ReportId::new(id).ok_or_else(|| bad("invalid report"))
}
/// The code and the reason in words, with IDs as they are written everywhere else.
fn refused<T: fmt::Display>(e: T) -> BusError {
    bad(&escaped(&e.to_string()))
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
    /// The report that the last entry made or changed.
    pub(crate) fn last(&self) -> Option<String> {
        self.active.map(|id| id.uuid().to_string())
    }
    /// Runs a template command.
    fn template(&mut self, cmd: &str, params: &V, ids: &mut dyn ObservationSource) -> Result<V, ver::VerError> {
        // The report's stored template or a built-in can be replayed without
        // external authority. Never grant a replay access to the file system.
        let env = ver::Env {
            kinds: &self.kinds,
            builtins: &self.builtins,
            roots: &fid_io_reg::RootSet::new(),
            principal: fid_io_reg::Principal::Script,
        };
        ver::execute(cmd, params, &mut self.backend, &env, ids)
    }
    /// `report.create_report@1` with a `template`: a name with or without `tmpl:`, or an ID, which means the
    /// project's own template before a built-in one.
    fn create_from(&mut self, params: &V, name: &str, ids: &mut dyn ObservationSource) -> Result<V, BusError> {
        let title = field(params, "title")?.clone();
        let call = |template: String, builtin: bool| {
            obj([("template", V::Str(template)), ("builtin", V::Bool(builtin)), ("title", title.clone())])
        };
        let full = if name.starts_with("tmpl:") { name.to_owned() } else { format!("tmpl:{name}") };
        let made = if starter::resolve_starter_name(&full).is_some() {
            self.template(ver::APPLY_TEMPLATE, &call(full, true), ids)
        } else if let Ok(id) = Uuid::parse(name) {
            match self.template(ver::APPLY_TEMPLATE, &call(id.to_string(), false), ids) {
                Err(ver::VerError::NotFound { .. }) => {
                    self.template(ver::APPLY_TEMPLATE, &call(id.to_string(), true), ids)
                }
                made => made,
            }
        } else {
            return Err(no_template(name));
        };
        let mut made = made.map_err(|e| match e {
            ver::VerError::NotFound { .. } => no_template(name),
            e => refused(e),
        })?;
        if let V::Obj(made) = &mut made {
            made.remove("template");
        }
        Ok(made)
    }
    fn apply(&mut self, cmd: &str, params: &V, ids: &mut dyn ObservationSource) -> Result<V, BusError> {
        let result = match (cmd, text(params, "template")) {
            (doc::CREATE_REPORT, Some(name)) => self.create_from(params, name, ids)?,
            _ => self.run(cmd, params, ids)?,
        };
        // Keeping the style of a report as a template changes nothing in the report.
        let changed = (cmd != "report.save_style@1").then(|| text(params, "report")).flatten();
        if let Some(raw) = text(&result, "report_id").or(changed) {
            self.active = Some(report_id(raw)?)
        }
        Ok(result)
    }
    fn run(&mut self, cmd: &str, params: &V, ids: &mut dyn ObservationSource) -> Result<V, BusError> {
        Ok(match cmd {
            doc::CREATE_REPORT
            | doc::ADD_PAGE
            | doc::ADD_BLOCK
            | doc::REMOVE_PAGE
            | doc::REMOVE_BLOCK
            | doc::SHOW_REPORT => doc::execute(cmd, params, &mut self.backend, &self.kinds, ids)
                .map_err(|e| explained(cmd, params, &e))?,
            ver::SAVE_TEMPLATE | ver::APPLY_TEMPLATE | ver::SHOW_TEMPLATE | ver::LIST_TEMPLATE => {
                self.template(cmd, params, ids).map_err(refused)?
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
                    .map_err(refused)?;
                let styles = match self.styles.entry(id) {
                    std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(Styles::for_report(&self.backend, &report).map_err(refused)?)
                    }
                };
                styles.sync_blocks(&report);
                style::commands::execute(cmd, params, &report, styles, &mut self.backend, &self.builtins)
                    .map_err(refused)?
            }
        })
    }
}
/// The refusal of a template that is not there, with the names that are.
fn no_template(name: &str) -> BusError {
    let short = |s: &starter::StarterDescriptor| s.name.trim_start_matches("tmpl:").to_owned();
    let names = starter::STARTERS.iter().map(short).collect::<Vec<_>>().join(", ");
    let name = escaped(&name.chars().take(80).collect::<String>());
    bad(&format!(
        "report.not_found: there is no template \"{name}\". The built-in ones are {names}. One that this project saved is \
         named by its ID, which report list-template shows"
    ))
}
/// The refusal of a report command, with what the caller can do about it.
fn explained(cmd: &str, params: &V, e: &doc::ReportError) -> BusError {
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
/// The report documents and templates of `project` at the head of `view`.
///
/// A report entry names the project that it was made in. That can be another one than `project`: the
/// project of which this one is a copy, or the namespace, which earlier versions took for the ID.
pub(crate) fn book(project: Uuid, view: &dyn StateView) -> Result<Book, BusError> {
    let mut book = Book::new(project)?;
    for (_, event) in view.project_events() {
        if let Some((report, moved)) = crate::page_layout::page_move(event)? {
            if let Some(moved) = moved {
                let before = book.backend.stored(&report).ok_or_else(|| bad("report not found"))?;
                let after = frame::moved(before, &moved, &book.kinds).map_err(refused)?;
                book.backend.replace(&report, after);
            }
            book.active = Some(report);
            continue;
        }
        if text(event.body(), "inspection") != Some("report") {
            continue;
        }
        let old = field(event.body(), "data")?;
        let mut ids = replay(old)?;
        let (cmd, params) = (text(old, "command").ok_or_else(|| bad("missing command"))?, field(old, "params")?);
        let made_in = text(params, "project").map(Uuid::parse).transpose().map_err(invalid)?;
        book.backend.set_project(made_in.unwrap_or(project));
        let value = book.apply(cmd, params, &mut ids)?;
        verify(old, &value, &ids)?;
    }
    book.backend.set_project(project);
    Ok(book)
}
/// `args` with the ID of the open project, and its name as the title if there is none, so that the entry
/// always has them. The caller can leave it out, or
/// give the namespace: `project create-project` returns both.
fn in_open_project(a: &Adapter, args: &V) -> Result<V, BusError> {
    let V::Obj(args) = args else { return Err(bad("the parameters are no object")) };
    if let Some(given) = args.get("project") {
        let id = if let V::Str(given) = given { Uuid::parse(given).ok() } else { None };
        if id.is_none_or(|id| id != a.project && id != a.namespace) {
            let given = if let V::Str(given) = given { given.as_str() } else { "the value of project" };
            return Err(bad(&format!(
                "report.not_found: {given} is not the open project, which is {}. Leave project out to use the open one",
                a.project
            )));
        }
    }
    let mut args = args.clone();
    args.insert("project".into(), V::Str(a.project.to_string()));
    if !args.contains_key("title") {
        let store = a.scan.as_ref().ok_or_else(|| bad("report.bad_params: missing title"))?.store();
        args.insert("title".into(), V::Str(fid_project_cmd::lifecycle::read_project_label(store)));
    }
    Ok(V::Obj(args))
}
pub(super) fn dispatch(a: &Adapter, view: &dyn StateView, args: &V, _: &HandlerCtx, _: bool) -> Reply {
    let mut book = book(a.project, view)?;
    let mut ids = Recording::new(SystemSource);
    let cmd = a.command.as_str();
    let named = (cmd == doc::CREATE_REPORT).then(|| in_open_project(a, args)).transpose()?;
    let args = named.as_ref().unwrap_or(args);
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
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use fid_bus::handler::{EntityId, EntityRef, SettingKey};
    use fid_canon::Digest;

    const NAMESPACE: Uuid = Uuid::from_u128(0x0190_0000_0000_4000_8000_0000_0000_0001);
    const PROJECT: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0002);

    struct Journal(Vec<(Digest, Arc<Event>)>);
    impl StateView for Journal {
        fn project_events(&self) -> &[(Digest, Arc<Event>)] {
            &self.0
        }
        fn entity(&self, _: &EntityId) -> Option<EntityRef<'_>> {
            None
        }
        fn head(&self) -> Digest {
            Digest([0; 32])
        }
        fn setting(&self, _: &SettingKey) -> Option<V> {
            None
        }
    }

    fn create(project: Uuid) -> V {
        obj([("title", V::Str("Housing".into())), ("project", V::Str(project.to_string()))])
    }

    /// Runs a command as version 0.1 did, which took the namespace for the project ID.
    fn entry(book: &mut Book, command: &str, params: &V) -> (Digest, Arc<Event>) {
        let mut ids = Recording::new(SystemSource);
        let result = book.apply(command, params, &mut ids).unwrap();
        let entry = event(command, "report", record(command, params, &result, ids.observations())).unwrap();
        (Digest([1; 32]), Arc::new(entry))
    }

    #[test]
    fn an_entry_with_the_namespace_as_its_project_stays_readable() {
        let mut old = Book::new(NAMESPACE).unwrap();
        let made = entry(&mut old, doc::CREATE_REPORT, &create(NAMESPACE));
        let report = field(field(made.1.body(), "data").unwrap(), "result").unwrap();
        let id = V::Str(text(report, "report_id").unwrap().to_owned());
        let page = entry(&mut old, doc::ADD_PAGE, &obj([("report", id.clone())]));

        let mut now = book(PROJECT, &Journal(vec![made, page])).unwrap();
        let mut ids = Recording::new(SystemSource);
        let shown = now.apply(doc::SHOW_REPORT, &obj([("report", id.clone())]), &mut ids).unwrap();
        assert!(matches!(field(&shown, "pages").unwrap(), V::Arr(pages) if pages.len() == 2));
        now.apply(doc::ADD_PAGE, &obj([("report", id)]), &mut ids).unwrap();

        // A new report belongs to the project, and a refusal names the ID as it was given.
        now.apply(doc::CREATE_REPORT, &create(PROJECT), &mut ids).unwrap();
        let e = now.apply(doc::CREATE_REPORT, &create(NAMESPACE), &mut ids).unwrap_err();
        assert!(e.detail().as_untrusted_str().contains(&NAMESPACE.to_string()), "{e:?}");
    }

    /// A kind that is registered without an example fails here.
    #[test]
    fn every_registered_kind_has_an_example() {
        let book = Book::new(PROJECT).unwrap();
        let kinds: Vec<_> = book.kinds.ids().map(|k| k.as_str().to_owned()).collect();
        assert_eq!(kinds, fid_report::blocks::examples::EXAMPLES.map(|e| e.kind));
    }
}
