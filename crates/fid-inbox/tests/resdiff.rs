#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[allow(dead_code)]
mod support;
use fid_bus::{
    error::BusError,
    handler::{EntityId, EntityRef, HandlerSet, SettingKey, StateView},
    principal::ChannelKind,
    validate::CommandTable,
};
use fid_canon::{parse, to_canonical_bytes as bytes, CValue as V};
use fid_gdt::chars::{
    dprof::{parse_profile, CharId, KeyVocabulary},
    interp::RegisterView,
    record::*,
    spec::{GoverningSpec, SpecError},
};
use fid_gdt::dmt_flow::status::JournalExtract;
use fid_inbox::{
    diff::{semres, show},
    EntrySource, ObjectRead,
};
use fid_io_reg::Principal;
use fid_journal::{branch::Branches, Field, OutputDigest, VerifiedEntry};
use fid_journal_cmd::BranchSource;
use fid_kdec::{Catalog, Decision, EvidenceBasis, Outcome, RuleRef};
use fid_kunc::UncertaintyStatement;
use fid_registry::{Catalogue, ContextTypes};
use fid_types::{Digest, SideEffect};
use fid_uuid::Uuid;
use std::{collections::BTreeMap, sync::Arc};
use support::*;

const SCENARIO: &[u8] = include_bytes!("../../../fixtures/viz/inbox-resdiff/scenario.json");
fn entity(i: usize) -> String {
    Uuid::from_u128(i as u128).to_string()
}
fn list<'a>(v: &'a V, key: &str) -> &'a [V] {
    let V::Arr(items) = get(v, key) else { panic!() };
    items
}
fn num(v: &V) -> f64 {
    let V::Num(n) = v else { panic!() };
    *n
}
fn build_result(i: usize, value: f64, run: &str, outcome: Outcome) -> ResultRecord {
    let inputs = parse(include_bytes!("../../../fixtures/gdt/record/flatness_inputs.json")).unwrap();
    let field = |k: &str| str_of(get(&inputs, k));
    let vocab = parse(include_bytes!("../../../fixtures/gdt/dprof/vocabulary.json")).unwrap();
    let keys = KeyVocabulary::new(list(&vocab, "keys").iter().map(str_of)).unwrap();
    let profile =
        parse_profile(include_bytes!("../../../fixtures/gdt/dprof/asme_placeholder_1.0.0.json"), &keys).unwrap();
    let journal =
        JournalExtract::load(include_bytes!("../../../fixtures/gdt/interp/flatness_signed/journal.json")).unwrap();
    let stmt = UncertaintyStatement::parse_canonical(include_bytes!("../../../fixtures/unc/stmt/valid/uec2_lpu.json"))
        .unwrap();
    let rule = RuleRef::parse(str_of(get(get(&inputs, "rule_stub"), "rule"))).unwrap();
    let resolved = Catalog::builtin().unwrap().resolve(&rule).unwrap();
    let decision = Decision::new(Some(&resolved), outcome, Some(EvidenceBasis::of(&stmt).unwrap())).unwrap();
    let spec = GoverningSpec::from_cvalue(get(&inputs, "spec"), |reason| SpecError::BadRequest { reason }).unwrap();
    ResultRecordBuilder::new(RunId::parse(run).unwrap(), CharId::parse(&format!("flat-{i}")).unwrap())
        .measurand(Measurand::parse(field("measurand")).unwrap())
        .evaluation_basis(EvaluationBasis::DirectReading)
        .value(Quantity::new(value, "si:m").unwrap())
        .uncertainty(Uncertainty::of(&stmt))
        .bind_decision(Some(&rule), Some(decision))
        .spec(spec)
        .algorithm(AlgorithmRef::parse("core.unit.normalise@1.0.0").unwrap())
        .kernel_version(KernelVersion::parse(field("kernel_version")).unwrap())
        .input_digests(
            InputDigests::new(
                list(&inputs, "input_digests").iter().map(|d| Digest::parse(str_of(d)).unwrap()).collect(),
            )
            .unwrap(),
        )
        .journal_entry(Digest::parse(field("journal_entry")).unwrap())
        .interpretation(&[], Some(&profile), &RegisterView::none(&journal))
        .finish()
        .unwrap()
}

struct Case {
    journal: Record,
    store: ResultStore,
    loc: BTreeMap<Digest, (String, String)>,
    hidden: Option<Digest>,
}
impl Case {
    fn put(&mut self, i: usize, v: f64, run: &str, decision: Outcome) {
        let record = build_result(i, v, run, decision);
        let digest = self.store.commit(Principal::Human, record).unwrap();
        self.loc.insert(digest, (run.into(), format!("flat-{i}")));
        self.journal
            .next_outputs
            .push(OutputDigest { entity: Some(entity(i)), digest: fid_canon::Digest(digest.to_bytes()) });
    }
    fn new() -> Self {
        let scenario = parse(SCENARIO).unwrap();
        let mut c = Self { journal: Record::new(), store: ResultStore::new(), loc: BTreeMap::new(), hidden: None };
        for (i, v) in list(&scenario, "old_values_m").iter().enumerate() {
            c.put(i + 1, num(v), "base", Outcome::Conforms);
        }
        c.journal.append("main", "inspection.record_result", SideEffect::W1, "person", obj([]), vec![]);
        c.journal.branch("review");
        for (i, command) in list(&scenario, "commands").iter().enumerate() {
            let mut events = vec![];
            if (2..=4).contains(&i) {
                let n = num(&list(&scenario, "changed_ids")[i - 2]) as usize;
                let v = num(&list(&scenario, "new_values_m")[i - 2]);
                let decision = if n == num(get(&scenario, "decision_change")) as usize {
                    Outcome::Nonconforms
                } else {
                    Outcome::Conforms
                };
                c.put(n, v, "realigned", decision);
                events.push(obj([("changed", string(&entity(n)))]));
            }
            c.journal.append(
                "agent/review/1",
                str_of(command),
                SideEffect::W1,
                "fixture",
                obj([("note", get(&scenario, "agent_text").clone())]),
                events,
            );
        }
        c
    }
    fn proposals(&self) -> Vec<fid_inbox::list::ProposalSummary> {
        fid_inbox::list::snapshot(&self.journal.branches, self, "main").unwrap()
    }
    fn detail(&self) -> show::ProposalDetail {
        let rows = self.proposals();
        show::show(&self.journal.branches, self, &rows, &rows[0].id).unwrap()
    }
}
impl BranchSource for Case {
    fn is_head(&self, id: &Digest) -> Result<bool, BusError> {
        Ok(self.journal.branches.knows_head(id))
    }
    fn branches(&self) -> Result<Branches, BusError> {
        Ok(self.journal.branches.clone())
    }
}
impl EntrySource for Case {
    fn visit(&self, visitor: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
        for e in &self.journal.entries {
            visitor(e.clone())?;
        }
        Ok(())
    }
    fn title(&self, command: &str) -> String {
        format!("Review {command}")
    }
    fn read_object(&self, digest: &Digest, limit: usize) -> ObjectRead {
        if self.hidden.as_ref() == Some(digest) {
            return ObjectRead::Missing;
        }
        let Some((run, ch)) = self.loc.get(digest) else { return ObjectRead::Missing };
        let raw = get_result(&self.store, Principal::Human, run, ch, None).unwrap();
        assert_eq!(fid_canon::digest_bytes(raw).0, digest.to_bytes());
        if raw.len() > limit {
            ObjectRead::TooLarge
        } else {
            ObjectRead::Bytes(raw.to_vec())
        }
    }
}
impl StateView for Case {
    fn entity(&self, _: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> fid_canon::Digest {
        fid_canon::Digest(self.journal.main().to_bytes())
    }
    fn setting(&self, _: &SettingKey) -> Option<V> {
        None
    }
}

#[test]
fn reviewing_either_span_uses_only_its_commands_and_brief() {
    let mut c = Case::new();
    let branch = "agent/review/1";
    let sample = parse(include_bytes!("../../../fixtures/viz/inbox-brief-hostile.json")).unwrap();
    let brief = get(&sample, "brief").clone();
    c.journal.append(
        branch,
        "agent.attach_brief",
        SideEffect::W1,
        "fixture",
        obj([("span_id", string("first")), ("brief", brief.clone())]),
        vec![],
    );
    c.journal.append(
        branch,
        "project.set_tags",
        SideEffect::W2,
        "fixture",
        obj([("span_id", string("second"))]),
        vec![],
    );
    let rows = c.proposals();
    assert_eq!(rows.len(), 3);
    let read = |span: &str| {
        let row = rows.iter().find(|p| p.span.as_ref().is_some_and(|tag| tag.as_untrusted() == span)).unwrap();
        show::show(&c.journal.branches, &c, &rows, &row.id).unwrap()
    };
    let first = read("first");
    assert_eq!(first.commands.len(), 1);
    assert_eq!(get(&first.commands[0], "id"), &string("agent.attach_brief"));
    assert_eq!(get(&first.header, "brief"), &brief);
    let second = read("second");
    assert_eq!(second.commands.len(), 1);
    assert_eq!(get(&second.commands[0], "id"), &string("project.set_tags"));
    assert_eq!(get(&second.header, "brief"), &V::Null);
    assert_eq!(get(&second.header, "verdict"), &string("brief_missing"));
}

#[test]
fn format_stored_results_and_recover_detached_rows() {
    let mut c = Case::new();
    let detail = c.detail();
    assert_eq!(bytes(&detail.semantic).unwrap(), include_bytes!("../../../fixtures/viz/inbox-resdiff/semantic.json"));
    assert_eq!(c.store.len(), 23);
    assert_eq!(detail.results.len(), 3);
    assert_eq!(detail.visual.changed, [entity(2), entity(9), entity(17)]);
    assert_eq!(get(&detail.results[0], "id"), &string(&entity(9)));
    assert_eq!(get(&detail.results[0], "decision_changed"), &V::Bool(true));
    assert_eq!(get(get(&detail.results[0], "old"), "outcome"), &string("CONFORMS"));
    assert_eq!(get(get(&detail.results[0], "new"), "outcome"), &string("NONCONFORMS"));
    for row in &detail.results {
        for side in ["old", "new"] {
            let cell = get(row, side);
            let digest = Digest::parse(str_of(get(cell, "digest"))).unwrap();
            let ObjectRead::Bytes(b) = c.read_object(&digest, 1 << 20) else { panic!() };
            let record = parse(&b).unwrap();
            assert_eq!(get(cell, "uec"), get(get(&record, "uncertainty"), "class"));
            let label = if fid_gdt::requires_provisional_label_bytes(&b) { "provisional" } else { "signed_off" };
            assert_eq!(get(cell, "interpretation"), &string(label));
            let value = get(&record, "value");
            let bits = u64::from_str_radix(str_of(get(value, "value")).trim_start_matches("0x"), 16).unwrap();
            let reported =
                fid_num::fmt::format(f64::from_bits(bits), &semres::display_spec(str_of(get(value, "unit"))).unwrap())
                    .unwrap();
            assert_eq!(str_of(get(cell, "value")), reported.value);
            assert_eq!(str_of(get(cell, "formatter")), reported.formatter.to_string());
            assert_eq!(str_of(get(cell, "provenance")), "Computed");
        }
    }
    assert_eq!(bytes(&detail.to_value()).unwrap(), bytes(&c.detail().to_value()).unwrap());
    c.hidden = Some(Digest::parse(str_of(get(get(&detail.results[2], "new"), "digest"))).unwrap());
    let missing = c.detail();
    assert_eq!(missing.results[2], obj([("id", string(&entity(17))), ("status", string("record_missing"))]));
    c.journal.entries[2] = c.journal.entries[2].clone().without(Field::Args);
    let detached = c.detail();
    assert_eq!(str_of(get(get(&detached.commands[1], "args"), "status")), "payload_removed");
}
#[test]
fn cli_and_mcp_dispatch_identical_read_only_layers() {
    let c = Arc::new(Case::new());
    let rows = c.proposals();
    let id = &rows[0].id;
    let defs = fid_inbox::command_defs().unwrap();
    let table = CommandTable::build(
        c.head(),
        defs,
        Catalogue::from_json(include_bytes!("../../../fixtures/core/bus/unit/catalogue.json")).unwrap(),
        &ContextTypes::new(),
    )
    .unwrap();
    assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());
    let mut set = HandlerSet::new();
    fid_inbox::register(&mut set, c.clone(), c.clone(), "main".into()).unwrap();
    let d = c.detail();
    assert_eq!(d.commands.len(), 7);
    let scenario = parse(SCENARIO).unwrap();
    for (cmd, expected) in d.commands.iter().zip(list(&scenario, "commands")) {
        assert_eq!(get(cmd, "id"), expected);
        assert_eq!(get(get(get(cmd, "args"), "untrusted"), "note"), get(&scenario, "agent_text"));
    }
    for channel in [ChannelKind::Cli, ChannelKind::Mcp] {
        let ctx = ctx(channel);
        let command = table.resolve("view.show_proposal", 1, ctx.principal()).unwrap();
        let p = command.validate_value(&obj([("id", string(id))]), &*c).unwrap();
        let (events, result) = set.get("view.show_proposal@1").unwrap().run_with_result(&*c, p.params(), &ctx).unwrap();
        assert!(events.is_empty());
        let value = result.unwrap();
        command.validate_result(&value).unwrap();
        assert_eq!(bytes(&value).unwrap(), bytes(&d.to_value()).unwrap());
    }
    let error = show::show(&c.journal.branches, &*c, &rows, "unknown").unwrap_err();
    assert_eq!(error.detail().as_untrusted_str(), "UnknownProposal");
}

#[cfg(feature = "gui")]
mod visual {
    use super::*;
    use fid_inbox::diff::visual::review::{Mode, Review};
    use fid_render::headless::{HeadlessError, Options, Renderer};
    use fid_replay::{
        fold::{DurableEntry, JournalReconstructor, MemJournalReader},
        snapshot::{DocState, FoldError, MemSnapshotCache, MemSnapshotTable, VecWarningSink},
    };
    use fid_view::draw::{Scene, Sprite};
    #[derive(Default)]
    struct Document(Vec<String>);
    impl DocState for Document {
        fn apply(&mut self, event: &V) -> Result<(), FoldError> {
            self.0.push(str_of(get(event, "changed")).into());
            Ok(())
        }
        fn digest(&self) -> Digest {
            Digest::from_bytes(fid_canon::digest_bytes(&self.encode()).0)
        }
        fn format_version() -> u32 {
            1
        }
        fn encode(&self) -> Vec<u8> {
            bytes(&V::Arr(self.0.iter().cloned().map(V::Str).collect())).unwrap()
        }
        fn decode(buf: &[u8], _: u32) -> Result<Self, FoldError> {
            let V::Arr(ids) = parse(buf).unwrap() else { panic!() };
            Ok(Self(ids.iter().map(|v| str_of(v).into()).collect()))
        }
    }
    #[test]
    fn fold_heads_and_compare_synchronized_layers() {
        let mut gpu = match Renderer::new(true) {
            Ok(g) => g,
            Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
                return fid_render_oracle::gate::unchecked("the result comparison").unwrap()
            }
            Err(e) => panic!("{e:?}"),
        };
        let c = Case::new();
        let before = c.journal.entries.clone();
        let hashes = c.loc.clone();
        let mut journal = MemJournalReader::new();
        for e in &before {
            let h = &e.header();
            let fid_journal::HeaderBody::Command(cmd) = &h.body else { panic!() };
            let to_digest = |d: fid_canon::Digest| Digest::from_bytes(d.0);
            journal.insert(DurableEntry {
                entry_hash: to_digest(h.hash),
                header_bytes: Some(bytes(&h.to_value()).unwrap()),
                logical_parent: h.logical_parent.map(to_digest),
                events_commitment: Some(to_digest(cmd.events_commit)),
                payload_bytes: Some(bytes(&e.payload().to_value()).unwrap()),
            });
        }
        let mut fold = JournalReconstructor {
            journal: &journal,
            snapshots: &MemSnapshotTable::new(),
            cache: &mut MemSnapshotCache::new(),
            warnings: &mut VecWarningSink::new(),
        };
        let view = fid_render_oracle::fixtures::ortho(320, 120);
        let mut review = Review::open(c.detail().visual, view, &mut fold, |doc: &Document| {
            let mut scene = Scene::default();
            for (i, x) in [(2, -2.), (9, 0.), (17, 2.), (20, -2.)] {
                let id = Uuid::from_u128(i);
                let y = if i == 20 {
                    -0.8
                } else if doc.0.contains(&id.to_string()) {
                    0.5
                } else {
                    0.
                };
                scene.points.push((
                    id,
                    vec![Sprite { id: [i as u32, 0], position: [x, y, 0.], colour: [0.12, 0.42, 0.7], size_px: 12 }],
                ));
            }
            Ok(scene)
        })
        .unwrap();
        let mut draw = |r: &Review| {
            r.render(&mut gpu, [320, 120], Options { force_software: true, ..Default::default() }).unwrap()
        };
        let ghosts = draw(&review);
        assert_eq!(ghosts.labels.len(), 3);
        assert!(ghosts.labels.iter().all(|(_, name)| name == "proposal"));
        let mask = include_str!("../../../fixtures/viz/inbox-resdiff/proposal-mask.txt");
        for x in [80, 160, 240] {
            for (row, line) in mask.lines().enumerate() {
                for (col, ink) in line.bytes().enumerate() {
                    let actual = ghosts.rgba[(34 + row) * 320 + x - 6 + col];
                    assert_eq!(
                        actual,
                        if ink == b'#' { [255, 255, 255, 255] } else { [33, 22, 11, 255] },
                        "{row} {col}"
                    );
                }
            }
        }
        review.toggle();
        let target = draw(&review);
        review.toggle();
        let source = draw(&review);
        assert_ne!(source.rgba, target.rgba);
        assert_eq!(source.labels, ghosts.labels);
        assert!(target.labels.is_empty());
        assert_eq!(source.rgba[34 * 320 + 154], [33, 22, 11, 255]);
        // A visible pixel outside the label must carry the proposal tint.
        assert!(source.rgba[44 * 320 + 160][0] > source.rgba[44 * 320 + 160][2]);
        review.drag(0.5);
        let wipe = draw(&review);
        assert_eq!(wipe.labels.len(), 2);
        assert!(wipe.labels.iter().all(|(_, text)| text == "proposal"));
        for (i, px) in wipe.rgba.iter().enumerate() {
            if i % 320 < 160 {
                assert_eq!(px, &target.rgba[i]);
            }
            if i % 320 >= 210 {
                assert_eq!(px, &source.rgba[i]);
            }
        }
        assert_eq!(wipe.rgba[34 * 320 + 160], [33, 22, 11, 255]);
        review.arrow(true);
        assert_ne!(draw(&review).rgba, wipe.rgba);
        review.mode = Mode::Split;
        let split = draw(&review);
        assert_ne!(split.rgba, wipe.rgba);
        assert!(!split.labels.is_empty());
        assert!(split.labels.iter().all(|(_, text)| text == "proposal"));
        assert!(split.rgba.chunks(320).any(|line| line[160..].contains(&[33, 22, 11, 255])));
        review.mode = Mode::Delta;
        let delta = draw(&review);
        assert_eq!(delta.rgba[92 * 320 + 80], [0, 0, 0, 255]);
        review.fly_to().unwrap();
        assert_eq!(review.layout.viewports["main"].camera, review.layout.viewports["v2"].camera);
        assert_eq!(c.journal.entries, before);
        assert_eq!(c.loc, hashes);

        // Exercise the actual panel and canvas. Both its first frame and a
        // toolbar change must render the review rather than the descriptor.
        use fid_inbox::panel::{InboxPanel, Tab};
        use fid_profile::{ProfileDoc, ProfileName};
        use fid_shell::{PanelId, PanelUi};
        review.mode = Mode::After;
        let expected = draw(&review).rgba;
        let mut available = Some(review);
        let case = Arc::new(c);
        let mut panel =
            InboxPanel::new(case.clone(), case.clone(), fid_journal::branch::BranchName::parse("main").unwrap());
        panel.refresh().unwrap();
        let id = panel.rows()[0].id.clone();
        panel
            .select(&id, &ProfileDoc::builtin(ProfileName::Lean), fid_types::PrincipalKind::Human, false, None)
            .unwrap();
        panel.bind_visual(gpu, [320, 120], Options { force_software: true, ..Default::default() }, move |_| {
            available.take().ok_or(fid_inbox::diff::visual::review::Error::Fold)
        });
        panel.select_tab(Tab::Visual);
        let canvas = |panel: &mut InboxPanel| {
            let mut ui = PanelUi::new(PanelId::parse("view.inbox").unwrap());
            panel.render(&mut ui);
            let nodes = ui.finish();
            assert!(nodes.iter().all(|n| !n.label.contains("source_head")));
            let image = nodes.into_iter().find_map(|node| node.viewport_image).unwrap();
            assert_eq!(image.size(), [320, 120]);
            image
        };
        assert_eq!(canvas(&mut panel).pixels(), expected.as_slice());
        panel
            .update_visual(|r| {
                r.toggle();
                Ok(())
            })
            .unwrap();
        assert_ne!(canvas(&mut panel).pixels(), expected.as_slice());
        assert_eq!(case.journal.entries, before);
        assert_eq!(case.loc, hashes);
    }
}

/// A host with a state at the heads, which has no such record, or whose state cannot be read.
struct WithState(Case, bool);

struct NoEntities(fid_types::Digest);

impl StateView for NoEntities {
    fn entity(&self, _: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> fid_canon::Digest {
        fid_canon::Digest(self.0.to_bytes())
    }
    fn setting(&self, _: &SettingKey) -> Option<V> {
        None
    }
}

impl EntrySource for WithState {
    fn visit(&self, visitor: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
        self.0.visit(visitor)
    }
    fn read_object(&self, digest: &Digest, limit: usize) -> ObjectRead {
        self.0.read_object(digest, limit)
    }
    fn state(&self, head: Digest) -> Result<Option<Box<dyn StateView>>, BusError> {
        if self.1 {
            return Ok(Some(Box::new(NoEntities(head))));
        }
        Err(BusError::Internal(
            fid_bus::error::InternalReason::Storage,
            fid_bus::error::Detail::new("the disk is gone"),
        ))
    }
}

#[test]
fn a_state_hides_no_missing_record_and_a_broken_one_is_named() {
    let mut c = Case::new();
    c.hidden = Some(Digest::parse(str_of(get(get(&c.detail().results[2], "new"), "digest"))).unwrap());
    let rows = c.proposals();
    let show = |c: &WithState| show::show(&c.0.journal.branches, c, &rows, &rows[0].id);
    let mut host = WithState(c, true);
    let missing = show(&host).unwrap();
    assert_eq!(missing.results[2], obj([("id", string(&entity(17))), ("status", string("record_missing"))]));
    host.1 = false;
    let e = format!("{:?}", show(&host).unwrap_err());
    assert!(e.contains("Internal(Storage") && !e.contains("JournalUnavailable"), "{e}");
}
