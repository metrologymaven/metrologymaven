//! The real application host, reopened between commands. Rejecting a
//! command, a head move or a stale edit must not rewrite earlier results.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
#[path = "inspection/fai.rs"]
mod fai;
use common::{obj, plain_host, roots, send, temp_dir, text_at, tracker};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{inspection::Inputs, Composition, InProcessHost, ProjectRef};
use fid_project::Uuid;
use fid_store::{OpenMode, Store};
use fid_surface::{Envelope, Outcome};
use std::path::Path;
fn s(value: &str) -> V {
    V::Str(value.into())
}
fn call(base: &Path, inputs: Inputs, cmd: &str, params: V) -> Envelope {
    let mut h = InProcessHost::with_host(
        plain_host(),
        PortKind::Cli,
        roots("work", "export", base),
        Composition::workspace().unwrap().with_inspection(inputs),
    )
    .unwrap()
    .with_catalog_settings(base.join("settings"));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    send(&mut tracker(h.into_transport()), cmd, params)
}
fn run(base: &Path, cmd: &str, params: V) -> V {
    let env = call(base, Inputs::default(), cmd, params);
    assert!(matches!(env.outcome, Outcome::Committed | Outcome::Computed), "{cmd} {env:?}");
    env.result.unwrap_or(V::Null)
}
fn create_report(base: &Path) -> (Uuid, V, V) {
    let project = Store::create(&base.join("p")).unwrap().location().uuid().to_owned();
    let summary = run(base, "report.create_report@1", obj(&[("title", s("Part")), ("project", s(&project))]));
    let report = s(&text_at(&summary, &["report_id"]).unwrap());
    let V::Obj(summary) = summary else { panic!() };
    let V::Arr(pages) = &summary["pages"] else { panic!() };
    (Uuid::parse(&project).unwrap(), report, s(&text_at(&pages[0], &["page_id"]).unwrap()))
}
fn first_payload(base: &Path, report: &V) -> V {
    let V::Obj(doc) = run(base, "report.show_report@1", obj(&[("report", report.clone())])) else { panic!() };
    let V::Arr(pages) = &doc["pages"] else { panic!() };
    let V::Obj(page) = &pages[0] else { panic!() };
    let V::Arr(blocks) = &page["blocks"] else { panic!() };
    let V::Obj(block) = &blocks[0] else { panic!() };
    let V::Obj(payload) = &block["payload"] else { panic!() };
    payload["value"].clone()
}
#[test]
fn chart_edits_check_project_definitions_and_replay_without_them() {
    use fid_report::blocks::chart::{ChartPayload, ChartType, SeriesRef};
    let base = temp_dir("chart-block");
    let (project, report, page) = create_report(&base);
    let series = SeriesRef::new("S").unwrap();
    let inputs = |namespace| {
        let mut inputs = Inputs::default();
        inputs.chart_series.entry(namespace).or_default().insert(series.clone(), ChartType::Trend);
        inputs
    };
    let initial = ChartPayload::new(ChartType::Trend, series.clone(), "", "", "", false).unwrap().to_value();
    let add = obj(&[("report", report.clone()), ("page", page), ("kind", s("chart")), ("payload", initial.clone())]);
    let added = call(&base, inputs(project), "report.add_block@1", add);
    assert_eq!(added.outcome, Outcome::Committed, "{added:?}");
    let block = s(&text_at(&added.result.unwrap(), &["block_id"]).unwrap());
    let set = |inputs, kind| {
        call(
            &base,
            inputs,
            "report.set_chart_block@1",
            obj(&[
                ("report", report.clone()),
                ("block", block.clone()),
                ("chart_type", s(kind)),
                ("series", s("S")),
                ("title", s("Bore")),
                ("x_label", s("Part")),
                ("y_label", s("Size")),
                ("legend", V::Bool(true)),
            ]),
        )
    };
    let headers = || common::journal_headers(&base.join("p"));
    let before = headers();
    assert_ne!(set(inputs(Uuid::NIL), "trend").outcome, Outcome::Committed);
    assert_ne!(set(inputs(project), "histogram").outcome, Outcome::Committed);
    assert_eq!(headers(), before);
    let edited = set(inputs(project), "trend");
    assert_eq!(edited.outcome, Outcome::Committed, "{edited:?}");
    assert_eq!(headers().len(), before.len() + 1);
    let expected = ChartPayload::new(ChartType::Trend, series, "Bore", "Part", "Size", true).unwrap();
    assert_eq!(first_payload(&base, &report), expected.to_value());
    run(&base, "journal.undo@1", obj(&[]));
    assert_eq!(first_payload(&base, &report), initial);
    std::fs::remove_dir_all(base).unwrap();
}
#[test]
fn views_verify_project_cas_and_reopen_the_pinned_edit_without_a_capture_index() {
    use fid_compose::inspection::CaptureIndex;
    use fid_report::blocks::view::{store::ManifestLinks, ViewPayload};
    use fid_store::cas::{BlobStore, PutOpts};
    use fid_types::Digest;
    use std::sync::{Arc, Mutex};
    fn parse_manifest(raw: &[u8]) -> Option<ManifestLinks> {
        let data = fid_canon::parse(raw).ok()?;
        Some(ManifestLinks {
            project: Uuid::parse(&text_at(&data, &["project"])?).ok()?,
            view: Uuid::parse(&text_at(&data, &["view"])?).ok()?,
            image_digest: Digest::parse(&text_at(&data, &["image_digest"])?).ok()?,
            view_digest: Digest::parse(&text_at(&data, &["view_digest"])?).ok()?,
        })
    }
    let base = temp_dir("view-block");
    let (project, report, page) = create_report(&base);
    let fixture = fid_canon::parse(include_bytes!("../../../fixtures/rpt/model/bracket_views/V1.json")).unwrap();
    let field = |key| text_at(&fixture, &[key]).unwrap();
    let id = Uuid::parse(&field("view")).unwrap();
    let headers = || common::journal_headers(&base.join("p"));
    let before_add = headers();
    let caption = "é".repeat(128);
    let long = fid_report::bind::view_block_payload(id, Some(&format!("{caption}x"))).unwrap();
    let refused = call(
        &base,
        Inputs::default(),
        "report.add_block@1",
        obj(&[
            ("report", report.clone()),
            ("page", page.clone()),
            ("kind", s("view")),
            ("payload", long.value().clone()),
        ]),
    );
    assert_eq!(refused.outcome, Outcome::Failed);
    assert_eq!(headers(), before_add);
    let initial = fid_report::bind::view_block_payload(id, Some(&caption)).unwrap().value().clone();
    let added = run(
        &base,
        "report.add_block@1",
        obj(&[("report", report.clone()), ("page", page), ("kind", s("view")), ("payload", initial.clone())]),
    );
    let before = headers();
    let cas = BlobStore::open_existing(&base.join("p").join(fid_store::layout::BLOBS_DIR)).unwrap();
    let put = |bytes: &[u8]| cas.put(bytes, PutOpts::default()).unwrap();
    let state = put(field("view_json").as_bytes());
    let hex = field("png_hex");
    let png: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let image = put(&png);
    let manifest = put(field("manifest_json").replace(&field("project"), &project.to_string()).as_bytes());
    let index = CaptureIndex {
        project,
        head: fid_journal::verify_header_value(before.last().unwrap()).unwrap(),
        views: [(id, state.digest())].into(),
        captures: [((id, state.digest(), image.digest()), manifest.digest())].into(),
        addresses: [state, image, manifest].into_iter().map(|a| (a.digest(), a)).collect(),
        parse_manifest,
    };
    let params = |caption| {
        obj(&[
            ("report", report.clone()),
            ("block", s(&text_at(&added, &["block_id"]).unwrap())),
            ("view", s(&id.to_string())),
            ("snapshot", s(image.digest().as_str())),
            ("caption", s(caption)),
        ])
    };
    let cmd = "report.set_view_block@1";
    let mut corrupt = index.clone();
    corrupt.addresses.insert(image.digest(), state);
    let inputs = Inputs { captures: Some(Arc::new(move |_, _| Some(Arc::new(corrupt.clone())))), ..Inputs::default() };
    assert_eq!(call(&base, inputs, cmd, params("Corrupt")).outcome, Outcome::Failed);
    assert_eq!(headers(), before);
    {
        let published = Arc::new(Mutex::new(index));
        let source = published.clone();
        let inputs = Inputs {
            captures: Some(Arc::new(move |namespace, _| {
                assert_eq!(namespace, project);
                Some(Arc::new(source.lock().unwrap().clone()))
            })),
            ..Inputs::default()
        };
        let mut host = InProcessHost::with_host(
            plain_host(),
            PortKind::Cli,
            roots("work", "export", &base),
            Composition::workspace().unwrap().with_inspection(inputs),
        )
        .unwrap();
        host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        let mut session = tracker(host.into_transport());
        let edited = send(&mut session, cmd, params("First"));
        assert_eq!(edited.outcome, Outcome::Committed, "{edited:?}");
        assert_eq!(send(&mut session, cmd, params("Stale")).outcome, Outcome::Failed);
        let hash = Digest::parse(edited.journal_entry_hash.as_deref().unwrap()).unwrap();
        published.lock().unwrap().head = fid_canon::Digest(hash.to_bytes());
        let next = send(&mut session, cmd, params("Second"));
        assert_eq!(next.outcome, Outcome::Committed, "{next:?}");
    }
    assert_eq!(headers().len(), before.len() + 2);
    let pinned = ViewPayload::from_value(&first_payload(&base, &report)).unwrap();
    assert_eq!(pinned.caption.unwrap().untrusted_value().as_str(), "Second");
    assert_eq!(pinned.view_digest, state.digest());
    assert_eq!(pinned.manifest_digest, manifest.digest());
    assert_eq!(pinned.snapshot_digest, image.digest());
    run(&base, "journal.undo@1", obj(&[]));
    assert_eq!(text_at(&first_payload(&base, &report), &["caption"]).as_deref(), Some("First"));
    run(&base, "journal.undo@1", obj(&[]));
    assert_eq!(first_payload(&base, &report), initial);
    std::fs::remove_dir_all(base).unwrap();
}
#[test]
fn workspace_cli_parses_layout_block_selections() {
    use fid_cli::{
        args::{Args, HandleReader},
        dispatch::{prepare, Prepared},
        gate::PreSend,
    };
    use fid_surface::roots::PrincipalKind;
    struct NoFiles;
    impl HandleReader for NoFiles {
        fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
            Err("no files".into())
        }
    }
    let tree = fid_compose::workspace_tree().unwrap();
    let report = "01932ce1-0a01-7000-8000-00000000000a";
    let a = "01932ce1-0a01-7000-8000-00000000000b";
    let b = "01932ce1-0a01-7000-8000-00000000000c";
    for (verb, option, value) in [("align-block-layout", "--mode", "left"), ("group-block-layout", "--action", "group")]
    {
        let list = format!("{a},{b}");
        let argv = ["report", verb, "--report", report, "--blocks", &list, option, value, "--json"].map(str::to_owned);
        let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
        let checked = prepare(&tree, PrincipalKind::Script, &argv, &mut args, &PreSend);
        let Prepared::Send { invocation, .. } = checked else { panic!("{checked:?}") };
        let V::Obj(fields) = invocation.params else { panic!() };
        assert_eq!(fields["blocks"], V::Arr(vec![s(a), s(b)]));
    }
}

#[test]
fn layout_edits_replay_snapped_frames_groups_breaks_and_page_moves() {
    use fid_report::{
        blocks::text::{RunBlockKind, RunBlockPayload},
        layout::frame::GridPitch,
    };
    let base = temp_dir("report-layout");
    let (_, report, page) = create_report(&base);
    let params = |args: &[(&str, V)]| {
        let mut args = args.to_vec();
        args.push(("report", report.clone()));
        obj(&args)
    };
    let command = |cmd, args: &[(&str, V)]| run(&base, cmd, params(args));
    let headers = || common::journal_headers(&base.join("p"));
    command("report.set_page_layout@1", &[("size", s("A3")), ("orientation", s("landscape"))]);
    let start = headers();
    let V::Obj(setup) = command("report.show_page_layout@1", &[]) else { panic!() };
    let V::Arr(pages) = &setup["pages"] else { panic!() };
    assert_eq!(text_at(&pages[0], &["page_width"]).as_deref(), Some("42000"));
    assert_eq!(headers(), start);
    let payload = RunBlockPayload::empty(RunBlockKind::Text).to_value();
    let add = |x| {
        let added =
            command("report.add_block@1", &[("page", page.clone()), ("kind", s("text")), ("payload", payload.clone())]);
        let block = s(&text_at(&added, &["block_id"]).unwrap());
        let inputs = Inputs { grid_pitch: Some(GridPitch::parse("2mm")), ..Inputs::default() };
        let moved = call(
            &base,
            inputs,
            "report.move_block_layout@1",
            params(&[
                ("block", block.clone()),
                ("x", s(x)),
                ("y", s("2mm")),
                ("w", s("10mm")),
                ("h", s("6mm")),
                ("snap", V::Bool(true)),
            ]),
        );
        assert_eq!(moved.outcome, Outcome::Committed, "{moved:?}");
        block
    };
    let a = add("4.8mm");
    let b = add("30mm");
    let blocks = V::Arr(vec![a.clone(), b.clone()]);
    let aligned = command("report.align_block_layout@1", &[("blocks", blocks.clone()), ("mode", s("left"))]);
    let V::Str(id) = &b else { panic!() };
    assert_eq!(text_at(&aligned, &["frames", id, "x"]).as_deref(), Some("400"));
    let order = command("report.order_block_layout@1", &[("block", a.clone()), ("op", s("front"))]);
    assert_eq!(order, obj(&[("z_order", V::Arr(vec![b.clone(), a.clone()]))]));
    let group = [("blocks", blocks), ("action", s("group"))];
    let before = headers();
    {
        use fid_bus::principal::SessionId;
        use fid_bus_api::{ApiReply, BusCall, BusPort};
        use fid_compose::OpenedProject;
        let comp = Composition::workspace().unwrap();
        let opened = OpenedProject::open(&base.join("p"), OpenMode::Write).unwrap();
        let (bus, _guard) = comp.compose_project(opened).unwrap().into_parts();
        let session = plain_host();
        let mut port = session.open(PortKind::Cli, SessionId::new("layout/preview").unwrap(), bus).unwrap();
        let preview = port.call(&BusCall {
            command: fid_types::CommandId::parse("report.group_block_layout@1").unwrap(),
            params: params(&group),
            dry_run: true,
        });
        assert!(matches!(preview, ApiReply::DryRun { .. }), "{preview:?}");
    }
    assert_eq!(headers(), before);
    let created = command("report.group_block_layout@1", &group);
    let group_id = s(&text_at(&created, &["group"]).unwrap());
    let duplicate = call(&base, Inputs::default(), "report.group_block_layout@1", params(&group));
    assert_ne!(duplicate.outcome, Outcome::Committed);
    assert_eq!(headers().len(), before.len() + 1);
    command("report.set_break_block_layout@1", &[("block", b.clone()), ("mode", s("keep_together"))]);
    command("report.move_block_layout@1", &[("block", a.clone()), ("dx", s("1mm"))]);
    let peer = command("report.move_block_layout@1", &[("block", b), ("dy", s("1mm"))]);
    assert_eq!(text_at(&peer, &["x"]).as_deref(), Some("500"));
    command("report.group_block_layout@1", &[("action", s("ungroup")), ("group", group_id)]);
    let other = command("report.add_page@1", &[]);
    let target = s(&text_at(&other, &["page_id"]).unwrap());
    let original = command("report.show_report@1", &[]);
    command("report.move_block_layout@1", &[("block", a), ("page", target), ("x", s("1mm"))]);
    assert_ne!(command("report.show_report@1", &[]), original);
    run(&base, "journal.undo@1", obj(&[]));
    assert_eq!(command("report.show_report@1", &[]), original);
    std::fs::remove_dir_all(base).unwrap();
}
#[test]
fn active_report_style_survives_reopen_and_undo() {
    let base = temp_dir("styles");
    let id = Store::create(&base.join("p")).unwrap().location().uuid().to_owned();
    let value = run(&base, "report.create_report@1", obj(&[("title", s("Part A")), ("project", s(&id))]));
    let id = s(&text_at(&value, &["report_id"]).unwrap());
    let read = || run(&base, "report.show_style@1", obj(&[("report", id.clone())]));
    let initial = read();
    let changed =
        run(&base, "report.set_style@1", obj(&[("report", id.clone()), ("role", s("body")), ("size", s("9.5pt"))]));
    assert_ne!(initial, changed);
    assert_eq!(read(), changed);
    run(&base, "journal.undo@1", obj(&[]));
    assert_eq!(read(), initial);
    std::fs::remove_dir_all(base).unwrap();
}

// Reproduce the original four-field inspection record through the real
// journal. The old writer never stored the starting style in the event.
fn append_legacy_style(base: &Path, id: &str, args: V, result: V) {
    use fid_bus::pipeline::RecordJournal;
    use fid_journal::{
        AiAssistance, AppendRequest, CommandDraft, DraftBody, EntryDraft, Journal, Manifests, PrincipalDraft,
        PrincipalKind,
    };
    use fid_store::ProjectLocation;
    use fid_types::{Determinism, SideEffect};

    let data = obj(&[
        ("command", s(&format!("{id}@1"))),
        ("params", args.clone()),
        ("result", result),
        ("ids", V::Arr(vec![])),
    ]);
    let body = obj(&[("inspection", s("report")), ("data", data)]);
    let event = obj(&[("type", s("ProjectOperation")), ("body", body)]);
    let (location, lock) = ProjectLocation::open(&base.join("p"), OpenMode::Write).unwrap();
    let journal = Journal::open(location, lock.unwrap(), "record").unwrap();
    let registry = Composition::workspace().unwrap().manifests().registry;
    let draft = EntryDraft {
        stream: "record".into(),
        branch: "main".into(),
        logical_parent: RecordJournal::branch_head(&journal, "main").unwrap(),
        time: fid_compose::host_time(),
        principal: PrincipalDraft { kind: PrincipalKind::Script, identity: s("test"), on_behalf_of: None },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry, kernel: fid_journal::NO_KERNEL_MANIFEST },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        body: DraftBody::Command(CommandDraft {
            id: id.into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: 0,
            args,
            events: vec![event],
            inputs: vec![],
            consumed_r1: vec![],
            outputs: vec![],
            algorithms: vec![],
            event_sources: vec![],
        }),
    };
    journal.append(AppendRequest::new(draft)).unwrap();
}

#[test]
fn legacy_report_style_reopens_and_still_verifies_the_entire_result() {
    use fid_report::{
        blocks::text::{RunBlockKind, RunBlockPayload},
        style::{defaults, set::StyleSet},
    };
    let output = |style: &StyleSet| obj(&[("style", fid_canon::parse(style.encode().unwrap().as_bytes()).unwrap())]);
    let initial = defaults::legacy_provisional().unwrap();
    assert!(initial.provisional);
    assert_eq!(initial.digest.as_str(), "sha256:764df208532017877e25226133baf06ad6418a2b8388b2159d29d0a4e95bb879");
    let mut edited = initial.clone();
    edited.roles.get_mut("body").unwrap().size = 950;
    for command in ["report.set_style", "report.set_block_style"] {
        let base = temp_dir("legacy-style");
        let (_, report, page) = create_report(&base);
        let mut target = vec![("report", report.clone())];
        if command == "report.set_block_style" {
            let payload = RunBlockPayload::empty(RunBlockKind::Text).to_value();
            let args = obj(&[("report", report.clone()), ("page", page), ("kind", s("text")), ("payload", payload)]);
            let added = run(&base, "report.add_block@1", args);
            target.push(("block", s(&text_at(&added, &["block_id"]).unwrap())));
        }
        let read = obj(&target);
        target.extend([("role", s("body")), ("size", s("9.5pt"))]);
        let args = obj(&target);
        append_legacy_style(&base, command, args.clone(), output(&edited));
        assert_eq!(run(&base, "report.show_style@1", read.clone()), output(&edited));
        if command == "report.set_block_style" {
            assert_eq!(run(&base, "report.show_style@1", obj(&[("report", report)])), output(&initial));
        }

        let mut corrupt = edited.clone();
        corrupt.name = "Tampered".into();
        append_legacy_style(&base, command, args, output(&corrupt));
        assert_eq!(call(&base, Inputs::default(), "report.show_style@1", read).outcome, Outcome::Failed);
        std::fs::remove_dir_all(base).unwrap();
    }
}

#[test]
fn saved_filters_are_versioned_and_nested_frames_resolve_committed_parents() {
    let base = temp_dir("catalog");
    common::new_project(&base);
    let first = run(&base, "stats.save_query_catalog@1", obj(&[("name", s("First"))]));
    let id = s(&text_at(&first, &["id"]).unwrap());
    let second = run(&base, "stats.save_query_catalog@1", obj(&[("name", s("Second")), ("id", id)]));
    let V::Obj(fields) = second else { panic!() };
    assert_eq!(fields["version"], V::Num(2.0));
    let root = run(&base, "align.create_frame@1", obj(&[("mode", s("nested")), ("name", s("Fixture"))]));
    let id = text_at(&root, &["id"]).unwrap();
    let child = run(
        &base,
        "align.create_frame@1",
        obj(&[("mode", s("nested")), ("name", s("Part")), ("parent_frame", s(&id))]),
    );
    assert_ne!(text_at(&child, &["id"]).unwrap(), id);
    std::fs::remove_dir_all(base).unwrap();
}
#[test]
fn constructions_resolve_only_authorised_geometry() {
    use fid_construct::{compound::Geometry, contract::ElementId, deriv_sys::Frame};
    let base = temp_dir("construction");
    common::new_project(&base);
    let key = ElementId::from_bytes([1; 16]).unwrap();
    let params = obj(&[("inputs", V::Arr(vec![s(&key.to_text())])), ("kind", s("csys"))]);
    let cmd = "construct.create_system_element@1";
    let refused = call(&base, Inputs::default(), cmd, params.clone());
    assert_ne!(refused.outcome, Outcome::Committed);
    let mut inputs = Inputs::default();
    inputs.geometry.elements.insert(
        key,
        Geometry::Frame(Frame { origin: [0.; 3], columns: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]] }).input(),
    );
    let created = call(&base, inputs, cmd, params);
    assert_eq!(created.outcome, Outcome::Committed, "{created:?}");
    assert!(text_at(&created.result.unwrap(), &["output_digest"]).is_some());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn ppap_resolves_the_entry_position_after_intervening_project_writes() {
    use fid_report_forms::hdr::PartRevisionId;
    let base = temp_dir("form-reopen");
    common::new_project(&base);
    let part = Uuid::parse("0190a3b2-0000-7000-8000-000000000013").unwrap();
    let rev = Uuid::parse("0190a3b2-0000-7000-8000-000000000012").unwrap();
    let draft = run(
        &base,
        "report.create_ppap@1",
        obj(&[("part_rev", s(&rev.to_string())), ("drawing_rev", s("0190a3b2-0000-7000-8000-000000000014"))]),
    );
    let id = text_at(&draft, &["ppap"]).unwrap();
    run(&base, "project.create_part@1", obj(&[("label", s("P")), ("id", s(&part.to_string()))]));
    let mut inputs = Inputs::default();
    inputs.forms.revisions.insert(part, PartRevisionId::new(rev).unwrap());
    let env = call(
        &base,
        inputs,
        "report.set_header_ppap@1",
        obj(&[
            ("ppap", s(&id)),
            ("parts", V::Arr(vec![s(&part.to_string())])),
            ("header", obj(&[("part_name", s("Plate"))])),
        ]),
    );
    assert_eq!(env.outcome, Outcome::Committed, "{env:?}");
    assert_eq!(env.result, Some(draft));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn catalog_follows_user_across_projects_and_registration_is_a_noop_on_repeat() {
    let root = temp_dir("user-settings");
    let source = common::new_project(&root);
    let other = root.join("second");
    drop(Store::create(&other).unwrap());
    run(
        &root,
        "project.create_part@1",
        obj(&[("label", s("part")), ("id", s("0190a3b2-0000-7000-8000-000000000013"))]),
    );
    let before = common::journal_headers(&source);
    let first = run(&root, "stats.save_query_catalog@1", obj(&[("name", s("Original"))]));
    let id = s(&text_at(&first, &["id"]).unwrap());
    assert_eq!(common::journal_headers(&source), before);
    let session = |open: bool| {
        let mut host = InProcessHost::with_host(
            plain_host(),
            PortKind::Cli,
            roots("work", "export", &root),
            Composition::workspace().unwrap(),
        )
        .unwrap()
        .with_catalog_settings(root.join("settings"));
        if open {
            host.open_project(ProjectRef::Handle("root:work/second".into()), OpenMode::Write).unwrap();
        }
        tracker(host.into_transport())
    };
    let updated = send(&mut session(true), "stats.save_query_catalog@1", obj(&[("name", s("Updated")), ("id", id)]));
    assert_eq!(updated.outcome, Outcome::Committed, "{updated:?}");
    let Some(V::Obj(updated)) = updated.result else { panic!() };
    assert_eq!(updated["version"], V::Num(2.));
    assert!(common::journal_headers(&other).is_empty());
    let register = || send(&mut session(false), "stats.register_catalog@1", obj(&[("project", s("root://work/p"))]));
    let created = register();
    assert_eq!(created.outcome, Outcome::Committed, "{created:?}");
    let user_dir = root.join("settings");
    let after = common::journal_headers(&user_dir);
    assert_eq!(after.len(), 3);
    let duplicate = register();
    assert_eq!(duplicate.outcome, Outcome::Computed, "{duplicate:?}");
    assert_eq!(text_at(&duplicate.result.unwrap(), &["status"]).as_deref(), Some("already_registered"));
    assert_eq!(common::journal_headers(&user_dir), after);
    let refreshed = send(&mut session(false), "stats.reindex_catalog@1", obj(&[]));
    assert_eq!(refreshed.outcome, Outcome::Committed, "{refreshed:?}");
    let Some(V::Obj(body)) = refreshed.result else { panic!() };
    let V::Arr(rows) = &body["per_project"] else { panic!() };
    assert_eq!(text_at(&rows[0], &["status"]).as_deref(), Some("AVAILABLE"));
    let page = send(&mut session(false), "stats.query_results@1", obj(&[]));
    assert_eq!(page.outcome, Outcome::Computed, "{page:?}");
    assert_eq!(common::journal_headers(&source), before);
    std::fs::remove_dir_all(root).unwrap();
}
