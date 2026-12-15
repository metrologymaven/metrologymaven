//! Exercise the bus through its effects check, with the document fixture as the host.
//! The fixture stages a private copy. Only the returned events are available for replay.

use super::*;
use fid_bus::error::PreconditionReason;
use fid_bus::{
    run_handler, BusError, CancelToken, Channel, ChannelKind, CommandTable, Detail, EntityId, EntityRef, Event,
    EventType, Handler, HandlerCtx, HandlerError, HandlerSet, Identity, PrincipalId, SessionId, SessionKey,
    SessionTable, SettingKey, StateView, ValidParams,
};
use fid_registry::{Catalogue, ContextTypes};
use fid_report::blocks::chart::command_defs;

struct Mcp(SessionKey);

impl Channel for Mcp {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Mcp
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(Identity::new(PrincipalId::new("chart-client").unwrap()))
    }
    fn session(&self) -> &SessionKey {
        &self.0
    }
}

impl StateView for Document {
    fn entity(&self, _: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn setting(&self, _: &SettingKey) -> Option<CValue> {
        None
    }
    fn head(&self) -> fid_canon::Digest {
        digest_bytes(&to_canonical_bytes(&CValue::Arr(self.backend.journal_values())).unwrap())
    }
}

struct StageChart {
    saved: MemoryBackend,
    series: BTreeMap<SeriesRef, ChartType>,
}

impl Handler for StageChart {
    fn run(&self, _: &dyn StateView, params: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let mut staged = self.saved.clone();
        let mut kinds = KindRegistry::new();
        kinds.register(Box::new(ChartBlockKind)).unwrap();
        let mut ctx = ChartCmdCtx { backend: &mut staged, kinds: &kinds, series: &self.series };
        if let Err(error) = execute_set_chart_block(&mut ctx, params.value()) {
            assert_eq!(staged, self.saved);
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(error.code())).into());
        }
        staged.journal()[self.saved.journal().len()..]
            .iter()
            .map(|event| Ok(Event::new(EventType::new(event.event_type())?, event.to_value())))
            .collect()
    }
}

#[test]
fn mcp_validates_and_stages_one_replayable_effect_matching_the_cli() {
    let mut doc = Document::new();
    let mut sessions = SessionTable::new();
    let channel = Mcp(sessions.open_session(SessionId::new("chart").unwrap()).unwrap());
    let ctx = HandlerCtx::derive(&sessions, &channel, 0, CancelToken::never()).unwrap();
    let table = CommandTable::build(
        digest_bytes(b"chart fixture"),
        command_defs().unwrap(),
        Catalogue::geo_frame().unwrap(),
        &ContextTypes::new(),
    )
    .unwrap();
    let command = table.resolve("report.set_chart_block", 1, ctx.principal()).unwrap();
    assert_eq!(command.def().effects, [SET_CHART_BLOCK]);
    let stage = StageChart { saved: doc.backend.clone(), series: doc.series.clone() };
    let mut handlers = HandlerSet::new();
    handlers.register(command.def().clone(), Box::new(stage)).unwrap();
    let mut params = CValue::Obj(BTreeMap::from([
        ("report".into(), CValue::Str(doc.report.uuid().to_string())),
        ("block".into(), CValue::Str(doc.block.to_string())),
        ("chart_type".into(), CValue::Str("pie".into())),
        ("series".into(), CValue::Str("S".into())),
        ("title".into(), CValue::Str("Bore 1".into())),
        ("x_label".into(), CValue::Str("Part".into())),
        ("y_label".into(), CValue::Str("Diameter (mm)".into())),
        ("legend".into(), CValue::Bool(true)),
    ]));
    assert_eq!(command.validate_value(&params, &doc).unwrap_err().keyword, "pattern");
    let invoke = |params: &CValue| {
        let valid = command.validate_json(&to_canonical_bytes(params).unwrap(), &doc).unwrap();
        run_handler(&handlers, SET_CHART_BLOCK, &doc, valid.params(), &ctx)
    };
    fields_mut(&mut params).insert("chart_type".into(), CValue::Str("histogram".into()));
    let err = invoke(&params).unwrap_err();
    assert_eq!(err.detail().as_untrusted_str(), "report.chart_type_mismatch");

    fields_mut(&mut params).insert("chart_type".into(), CValue::Str("trend".into()));
    let mut journal = doc.backend.journal_values();
    let checked = invoke(&params).unwrap();
    assert_eq!(checked.command().as_str(), SET_CHART_BLOCK);
    let [event] = checked.events() else { panic!("expected a single chart edit") };
    assert_eq!(event.type_id().as_str(), SET_CHART_BLOCK);
    let wire = Event::from_json(&to_canonical_bytes(&event.to_value()).unwrap()).unwrap();
    journal.push(wire.body().clone());
    let replay = replay_exact(&journal, &doc.kinds, doc.backend.project());
    assert_eq!(replay.outcome, ReplayOutcome::Identical);

    let result = doc.set("trend", "S").unwrap();
    command.validate_result(&result).unwrap();
    assert_eq!(doc.backend.journal_values(), journal);
    assert_eq!(doc.backend.stored(&doc.report).unwrap().digest, replay.reports[&doc.report].1);
}
