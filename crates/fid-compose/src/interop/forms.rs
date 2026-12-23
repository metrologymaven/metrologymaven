//! A scratch template backend is rebuilt from authenticated snapshots on
//! the current branch. No writable cache can survive a head move or abort.
use super::*;
use fid_mig::templ::{self, adopt, check, fill, map, Actor, Observations, Store, Version};
use fid_report::bind::{
    resolve::{FieldSource, FieldValue, RowSource},
    FieldId, JournalHead,
};
use fid_types::Digest;
fn refused(e: templ::Error) -> BusError {
    bad(format!("{} {}", e.code, e.binding))
}
/// Who makes or adopts a form version. An agent is named with its session, which is recorded.
fn actor(ctx: &HandlerCtx) -> Result<Actor, BusError> {
    let id = ctx.principal().id().as_str().to_string();
    Ok(match ctx.principal().kind() {
        PrincipalKind::Human => Actor::Human { user: id },
        PrincipalKind::Agent => Actor::Agent { agent: id, session: observe::session_number(ctx)? },
        _ if observe::named_actor().is_some_and(|a| a.agent) => {
            Actor::Agent { agent: id, session: observe::session_number(ctx)? }
        }
        _ => Actor::Script { user: id },
    })
}
fn save(store: &Store, v: &Version, id: &str, report: Option<map::ImportReport>) -> Reply {
    let snapshot = store.snapshot(v).map_err(refused)?;
    let form = store.draft(v).map_err(refused)?.form();
    let mut result = BTreeMap::from([
        ("template_version".into(), Str(v.reference())),
        ("form_map_digest".into(), Str(form.digest().to_string())),
        ("form_map".into(), form.value().clone()),
    ]);
    if let Some(r) = report {
        let n = |i: usize| CValue::Num(i as f64);
        result.insert(
            "import_report".into(),
            obj([
                ("macros", n(r.macros)),
                ("formulas", n(r.formulas)),
                ("embedded_objects", n(r.embedded_objects)),
                ("external_links", n(r.external_links)),
                ("sheets", n(r.sheets)),
                ("cells", n(r.cells)),
            ]),
        );
    }
    let body = obj([("command", Str(id.into())), ("snapshot", snapshot)]);
    let event = Event::new(EventType::new("ProjectOperation")?, body);
    Ok(HandlerOutcome::with_result(vec![event], Some(Obj(result))))
}

struct Data<'a> {
    headers: RowSource,
    rows: Vec<RowSource>,
    records: BTreeMap<Uuid, &'a ResultRow>,
}
impl FieldSource for Data<'_> {
    fn field(&self, id: &FieldId) -> Option<FieldValue> {
        self.headers.get(id).cloned()
    }
    fn rows(&self, table: &FieldId) -> Vec<RowSource> {
        if table.as_str() == "characteristics" {
            self.rows.clone()
        } else {
            Vec::new()
        }
    }
    fn transcription(&self, id: &Uuid) -> Option<&ResultRow> {
        self.records.get(id).copied()
    }
}
fn data<'a>(tree: &Tree, input: &'a records::Rows, run: &str) -> Result<Data<'a>, BusError> {
    let active = tree.active_stage();
    let mut data = Data { headers: BTreeMap::new(), rows: vec![], records: BTreeMap::new() };
    let string =
        |s: &str| fid_report::doc::Untrusted::text(s).map(FieldValue::Text).map_err(|_| bad("invalid form text"));
    for stage in tree.live_stages() {
        if !(if run == "active" {
            stage == active
        } else {
            tree.stage(&stage).is_some_and(|s| s.run().to_string() == run)
        }) {
            continue;
        }
        for row in input.get(&stage).into_iter().flatten() {
            let id = Uuid::parse(row.result_id()).map_err(|_| failure("invalid result"))?;
            if data.records.insert(id, row).is_some() {
                return Err(bad("duplicate result across stages"));
            }
            let mut fields = BTreeMap::new();
            for &key in Field::ALL {
                let Some(value) = row.get(key) else { continue };
                let name = FieldId::new(key.as_str()).ok_or_else(|| bad("invalid report field"))?;
                let v = if key == Field::Actual { FieldValue::Result(id) } else { string(value)? };
                fields.insert(name, v);
            }
            if let Some(value) = fields.get(&FieldId::new("status").ok_or_else(|| bad("status"))?).cloned() {
                fields.insert(FieldId::new("decision").ok_or_else(|| bad("decision"))?, value);
            }
            data.rows.push(fields);
        }
    }
    let first = data.rows.first().ok_or_else(|| missing("run has no transcribed results"))?;
    for key in [Field::PartId, Field::TimestampText, Field::SourceSoftware, Field::SourceVersion] {
        let name = FieldId::new(key.as_str()).ok_or_else(|| bad("invalid report field"))?;
        if let Some(v) = first.get(&name) {
            if data.rows.iter().all(|r| r.get(&name) == Some(v)) {
                data.headers.insert(name, v.clone());
            }
        }
    }
    Ok(data)
}

struct Pending(fill::PreparedFill);
impl PreparedFile for Pending {
    fn place(self: Box<Self>) -> Result<(), BusError> {
        self.0.place().map(|_| ()).map_err(refused)
    }
    fn discard(self: Box<Self>) {}
}

pub(super) fn run(host: &Host, view: &dyn StateView, tree: &Tree, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
    let roots = root_set(&host.roots)?;
    let mut store = Store::new(host.namespace);
    let mut versions = BTreeMap::new();
    for (_, event) in view.project_events() {
        if event.type_id().as_str() != "ProjectOperation" {
            continue;
        }
        let Obj(data) = event.body() else { continue };
        if !matches!(data.get("command"),Some(Str(s)) if s==map::COMMAND || s==adopt::COMMAND) {
            continue;
        }
        let version = store.replay_snapshot(get(data, "snapshot")?).map_err(refused)?;
        versions.insert(version.reference(), version);
    }
    let id = host.id.as_str();
    if id == map::COMMAND {
        let form = file(&host.roots, ctx, &host.def, "form", text(args, "form")?)?;
        let bindings = if args.contains_key("bindings") {
            Some(file(&host.roots, ctx, &host.def, "bindings", text(args, "bindings")?)?)
        } else {
            None
        };
        let ids = {
            let mut source = fid_project_cmd::lock_source(&host.ids);
            let mut ids = fid_project::IdService::new(host.namespace, &mut *source, tree);
            let mut next = || ids.new_v7().map_err(|_| failure("id unavailable"));
            Observations { template: next()?, page: next()?, block: next()? }
        };
        let p = map::Import { form: &form, bindings: bindings.as_deref(), name: text(args, "name")?, ids };
        let mut formats = fid_io_reg::Registry::new();
        fid_io_res::csv::xlsx::register(&mut formats).map_err(|_| failure("workbook detector"))?;
        let reg = fid_mig::src::reg::embedded().map_err(|_| failure("source register"))?;
        let io = map::Inputs { roots: &roots, formats: &formats, register: &reg };
        let handles: Vec<&str> = [Some(form.as_str()), bindings.as_deref()].into_iter().flatten().collect();
        let files = host.files(&roots, Principal::Script, &handles, dry)?;
        let (v, r) = store.import_form(&io, &actor(ctx)?, p).map_err(refused)?;
        files.keep(&roots)?;
        return save(&store, &v, id, Some(r));
    }
    let version = versions.get(text(args, "template")?).ok_or_else(|| missing("template_not_found"))?;
    if id == adopt::COMMAND {
        let digest = Digest::parse(text(args, "expected_digest")?).map_err(bad)?;
        let adopted = store.adopt_form_map(&actor(ctx)?, version, &digest, &observe::utc_now()?).map_err(refused)?;
        return save(&store, &adopted, id, None);
    }
    let head = Digest::from_bytes(view.head().0);
    if args.contains_key("head") && text(args, "head")? != head.as_str() {
        return Err(missing("head mismatch"));
    }
    let input = records::rows(tree, view)?;
    let run_id = text(args, "run")?;
    let fields = data(tree, &input, run_id)?;
    let run = check::Run { id: run_id, head: JournalHead::new(head), fields: &fields, records: BTreeMap::new() };
    if id == check::COMMAND {
        let result = store.check_form_map(version, &run).map_err(refused)?;
        return Ok(HandlerOutcome::with_result(vec![], Some(result)));
    }
    let flag = |k: &str| matches!(args.get(k), Some(Bool(true)));
    let import = templ::command_defs()
        .map_err(failure)?
        .into_iter()
        .find(|d| d.id == "migrate.import_form")
        .ok_or_else(|| failure("form input"))?;
    let form = file(&host.roots, ctx, &import, "form", text(args, "form")?)?;
    let target = text(args, "target")?;
    file(&host.roots, ctx, &host.def, "target", target)?;
    let opts = fill::Fill::from_target(&form, target, flag("allow_truncate"), flag("release")).map_err(refused)?;
    let files = host.files(&roots, Principal::Script, &[form.as_str()], dry)?;
    let (result, pending) = if dry {
        (store.render_fill(&roots, version, &run, opts).map_err(refused)?.2, None)
    } else {
        let plan = store.prepare_fill(&roots, version, &run, opts).map_err(refused)?;
        (plan.result.clone(), Some(plan))
    };
    files.keep(&roots)?;
    let event = Event::new(EventType::new(id)?, result.clone());
    let mut out = HandlerOutcome::with_result(vec![event], Some(result));
    if let Some(plan) = pending {
        out.prepared.push(Box::new(Pending(plan)));
    }
    Ok(out)
}
