//! RPT.DESIGN.PLACE.ARRANGE AC-1..5 and RPT.DESIGN.PLACE.FLOW AC-4.
//! The fixture supplies input lengths only. Expected positions, gap remainders,
//! and stacking orders are hand-labelled independently of the layout code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_project::{Bits, IdError, ObservationSource, Uuid};
use fid_replay::ReplayOutcome;
use fid_report::doc::stub::TextStub;
use fid_report::doc::{
    execute as doc, BlockId, KindRegistry, PageId, ReportBackend, ReportId, ADD_BLOCK, ADD_PAGE, CREATE_REPORT,
};
use fid_report::layout::edit::invoke_cli;
use fid_report::layout::flow::{BreakMode, BreakRule};
use fid_report::layout::frame::{
    execute as move_frame, replay_exact, BlockFrame, GridPitch, ReportFrames, MOVE_BLOCK_LAYOUT,
};
use fid_report::layout::page::{execute as page_edit, LayoutError, MemoryProject, SET_PAGE_LAYOUT};

const FIXTURE: &[u8] = include_bytes!("../../../fixtures/rpt/design/four_blocks/report.json");
const ALIGN: &str = "align-block-layout";
const GROUP: &str = "group-block-layout";
const ORDER: &str = "order-block-layout";
const BREAK: &str = "set-break-block-layout";

#[derive(Default)]
struct Ids(u64);

impl ObservationSource for Ids {
    fn now_ms(&mut self) -> Result<u64, IdError> {
        Ok(1_763_510_400_000 + self.0)
    }
    fn random_bits(&mut self, n: u32) -> Result<Bits, IdError> {
        self.0 += 1;
        Bits::new(n, u128::from(self.0))
    }
}

fn text(value: impl ToString) -> CValue {
    CValue::Str(value.to_string())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

fn get<'a>(value: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(map) = value else { panic!("expected object containing {key}") };
    &map[key]
}

fn uuid(value: &CValue) -> Uuid {
    let CValue::Str(s) = value else { panic!("expected UUID") };
    Uuid::parse(s).unwrap()
}

struct World {
    project: MemoryProject,
    project_id: Uuid,
    kinds: KindRegistry,
    ids: Ids,
    report: ReportId,
    page: PageId,
    blocks: [BlockId; 4],
}

impl World {
    fn build() -> Self {
        let fixture = parse(FIXTURE).unwrap();
        let project_id = uuid(get(&fixture, "project"));
        let mut project = MemoryProject::new(project_id);
        let mut kinds = KindRegistry::new();
        kinds.register(Box::new(TextStub)).unwrap();
        let mut ids = Ids::default();
        let create = obj([("title", get(&fixture, "title").clone()), ("project", text(project_id))]);
        let summary = doc(CREATE_REPORT, &create, &mut project, &kinds, &mut ids).unwrap();
        let report = ReportId::new(uuid(get(&summary, "report_id"))).unwrap();
        let CValue::Arr(pages) = get(&summary, "pages") else { panic!("no pages") };
        let page = PageId::new(uuid(get(&pages[0], "page_id"))).unwrap();
        let CValue::Arr(inputs) = get(&fixture, "blocks") else { panic!("no blocks") };
        let mut blocks = Vec::new();
        for input in inputs {
            let add = obj([
                ("report", text(report.uuid())),
                ("page", text(page.uuid())),
                ("kind", text("text")),
                ("payload", obj([("text", get(input, "text").clone())])),
            ]);
            let result = doc(ADD_BLOCK, &add, &mut project, &kinds, &mut ids).unwrap();
            blocks.push(BlockId::new(uuid(get(&result, "block_id"))).unwrap());
        }
        let blocks = blocks.try_into().unwrap();
        let mut w = Self { project, project_id, kinds, ids, report, page, blocks };
        for (i, input) in inputs.iter().enumerate() {
            let coords = ["x", "y", "w", "h"].map(|key| (key, get(input, key).clone()));
            w.place(i, &coords).unwrap();
        }
        assert_eq!(w.project.journal().len(), 9);
        w
    }

    fn add_page(&mut self) -> Uuid {
        let params = obj([("report", text(self.report.uuid())), ("after", text(self.page.uuid()))]);
        let result = doc(ADD_PAGE, &params, &mut self.project, &self.kinds, &mut self.ids).unwrap();
        uuid(get(&result, "page_id"))
    }

    fn place(&mut self, index: usize, params: &[(&str, CValue)]) -> Result<CValue, LayoutError> {
        let mut fields =
            params.iter().map(|(key, v)| (key.to_string(), v.clone())).collect::<std::collections::BTreeMap<_, _>>();
        fields.insert("report".into(), text(self.report.uuid()));
        fields.insert("block".into(), text(self.blocks[index].uuid()));
        move_frame(MOVE_BLOCK_LAYOUT, &CValue::Obj(fields), &mut self.project, &self.kinds, &GridPitch::new(100))
    }

    fn selected(&self, indices: &[usize]) -> String {
        indices.iter().map(|&i| self.blocks[i].uuid().to_string()).collect::<Vec<_>>().join(",")
    }

    fn state(&self) -> &ReportFrames {
        self.project.frames(&self.report).unwrap()
    }

    fn frames(&self) -> [BlockFrame; 4] {
        self.blocks.map(|block| self.state().get(&block).unwrap())
    }

    fn invoke(&mut self, args: &[&str]) -> Result<CValue, LayoutError> {
        let report = self.report.uuid().to_string();
        let mut full = args.to_vec();
        full.extend(["--report", &report, "--json"]);
        invoke_cli(&mut self.project, &self.kinds, &mut self.ids, &full)
    }

    /// Preview and execute the same CLI command. Only a committed group consumes
    /// an ID. All placement operations must preserve the whole report document.
    fn commit(&mut self, args: &[&str]) -> CValue {
        let before = self.project.clone();
        let draws = self.ids.0;
        let mut preview_args = args.to_vec();
        preview_args.push("--dry-run");
        let preview = self.invoke(&preview_args).unwrap();
        assert_eq!(self.project, before);
        assert_eq!(self.ids.0, draws);
        let result = self.invoke(args).unwrap();
        if args[0] == GROUP && args.contains(&"group") {
            assert_eq!(preview, obj([("group", CValue::Null)]));
            assert_eq!(self.ids.0, draws + 1);
        } else {
            assert_eq!(preview, result);
            assert_eq!(self.ids.0, draws);
        }
        assert_eq!(self.project.docs(), before.docs());
        assert_eq!(self.project.layout(&self.report), before.layout(&self.report));
        assert_eq!(self.project.journal().len(), before.journal().len() + 1);
        let event = self.project.journal().last().unwrap();
        assert_eq!(get(event, "type"), &text(format!("report.{}@1", args[0].replace('-', "_"))));
        let doc = self.project.load(&self.report).unwrap().unwrap();
        assert_eq!(get(event, "report_digest"), &text(doc.digest.as_str()));
        let prior = before.frames(&self.report).unwrap().digest().unwrap();
        assert_eq!(get(event, "prior_frames_digest"), &text(prior.as_str()));
        assert_eq!(get(event, "frames_digest"), &text(self.state().digest().unwrap().as_str()));
        self.check_replay();
        result
    }

    fn reject(&mut self, args: &[&str], code: &str) {
        let before = self.project.clone();
        let draws = self.ids.0;
        let error = self.invoke(args).unwrap_err();
        assert_eq!(error.code(), code, "{args:?}: {error}");
        assert_eq!(self.project, before);
        assert_eq!(self.ids.0, draws);
    }

    fn check_replay(&self) {
        let replay = replay_exact(self.project.journal(), &self.kinds, self.project_id);
        assert_eq!((replay.outcome, replay.first_mismatch), (ReplayOutcome::Identical, None));
        assert_eq!(replay.frames.get(&self.report), Some(self.state()));
        assert_eq!(replay.layouts.get(&self.report), self.project.layout(&self.report));
        assert_eq!(replay.reports[&self.report].1, self.project.load(&self.report).unwrap().unwrap().digest);
    }

    fn group_pair(&mut self) -> Uuid {
        let pair = self.selected(&[0, 1]);
        let result = self.commit(&[GROUP, "--action", "group", "--blocks", &pair]);
        let group = uuid(get(&result, "group"));
        assert_eq!(self.state().groups[&group], [self.blocks[0], self.blocks[1]].into_iter().collect());
        group
    }
}

#[test]
fn repeated_selection_flags_and_a_comma_list_produce_the_same_edit() {
    let mut w = World::build();
    let mut other = World::build();
    let a = w.selected(&[0]);
    let b = w.selected(&[1]);
    let pair = w.selected(&[0, 1]);
    let repeated = w.commit(&[ALIGN, "--blocks", &a, "--blocks", &b, "--mode", "left"]);
    let joined = other.commit(&[ALIGN, "--blocks", &pair, "--mode", "left"]);
    assert_eq!(repeated, joined);
    assert_eq!(w.project, other.project);
}

#[test]
fn ac1_left_align_preserves_every_other_field() {
    let mut w = World::build();
    let initial = w.frames();
    assert_eq!(initial.map(|b| b.x), [1000, 3100, 5000, 9000]);
    let all = w.selected(&[0, 1, 2, 3]);
    let result = w.commit(&[ALIGN, "--blocks", &all, "--mode", "left"]);
    let expected = initial.map(|f| BlockFrame { x: 1000, ..f });
    assert_eq!(w.frames(), expected);
    for (block, frame) in w.blocks.iter().zip(expected) {
        assert_eq!(get(get(&result, "frames"), &block.uuid().to_string()), &frame.to_value());
    }
}

#[test]
fn ac2_distribute_in_geometric_order_giving_first_gaps_the_remainder() {
    for (mode, expected) in
        [("distribute-horizontal", [1000, 3667, 6334, 9000]), ("distribute-vertical", [1000, 3668, 6337, 9004])]
    {
        let mut w = World::build();
        let mut frames = w.frames();
        let shuffled = w.selected(&[2, 0, 3, 1]);
        w.commit(&[ALIGN, "--blocks", &shuffled, "--mode", mode]);
        for (frame, position) in frames.iter_mut().zip(expected) {
            if mode == "distribute-horizontal" {
                frame.x = position;
            } else {
                frame.y = position;
            }
        }
        assert_eq!(w.frames(), frames);
    }
}

#[test]
fn tied_positions_are_distributed_by_id_even_when_input_is_reversed() {
    let mut w = World::build();
    w.place(2, &[("x", text("31mm"))]).unwrap();
    assert!(w.blocks[1] < w.blocks[2]);
    let reversed = w.selected(&[3, 2, 1, 0]);
    w.commit(&[ALIGN, "--blocks", &reversed, "--mode", "distribute-horizontal", "--reference", "body"]);
    assert_eq!(w.frames().map(|f| f.x), [1000, 3667, 6334, 9000]);
}

#[test]
fn body_alignment_replays_against_the_page_override() {
    let mut w = World::build();
    let params = obj([
        ("report", text(w.report.uuid())),
        ("page", text(w.page.uuid())),
        ("size", text("A4")),
        ("orientation", text("landscape")),
        ("margins", text("10mm,15mm,20mm,25mm")),
        ("header", text("7mm")),
        ("footer", text("8mm")),
    ]);
    page_edit(SET_PAGE_LAYOUT, &params, &mut w.project, &w.kinds).unwrap();
    let block = w.selected(&[0]);
    w.commit(&[ALIGN, "--blocks", &block, "--mode", "right", "--reference", "body"]);
    w.commit(&[ALIGN, "--blocks", &block, "--mode", "bottom", "--reference", "body"]);
    // Landscape body (297 - 15 - 25) × (210 - 10 - 20 - 7 - 8) mm.
    assert_eq!(w.frames()[0], BlockFrame { x: 24700, y: 15500, w: 1000, h: 1000 });
}

#[test]
fn centre_rounds_down_in_negative_space_and_body_excludes_margins() {
    let mut w = World::build();
    w.place(0, &[("x", text("-79.99mm")), ("w", text("10.01mm"))]).unwrap();
    let pair = w.selected(&[0, 1]);
    let rest = w.frames();
    w.commit(&[ALIGN, "--blocks", &pair, "--mode", "centre-horizontal", "--reference", "selection"]);
    // floor((-7999 + 4100) / 2) = -1950. Both half widths round down to 500.
    assert_eq!(w.frames().map(|f| f.x), [-2450, -2450, 5000, 9000]);
    w.commit(&[ALIGN, "--blocks", &pair, "--mode", "centre-vertical", "--reference", "body"]);
    assert_eq!(w.frames().map(|f| f.y), [12350, 12350, 6400, 9004]);
    w.commit(&[ALIGN, "--blocks", &pair, "--mode", "right", "--reference", "body"]);
    assert_eq!(w.frames().map(|f| f.x), [15999, 16000, 5000, 9000]);
    w.commit(&[ALIGN, "--blocks", &pair, "--mode", "bottom", "--reference", "body"]);
    assert_eq!(w.frames().map(|f| f.y), [24700, 24699, 6400, 9004]);
    w.commit(&[ALIGN, "--blocks", &pair, "--mode", "top", "--reference", "body"]);
    assert_eq!(w.frames().map(|f| f.y), [0, 0, 6400, 9004]);
    assert_eq!(w.frames()[2..], rest[2..]);
}

#[test]
fn ac3_group_moves_from_either_member_then_ungroups() {
    let mut w = World::build();
    let before = w.frames();
    let group = w.group_pair();
    assert_eq!(w.frames(), before);
    let overlapping = w.selected(&[1, 2]);
    w.reject(&[GROUP, "--action", "group", "--blocks", &overlapping], "report.layout_invalid");
    let count = w.project.journal().len();
    w.place(0, &[("dx", text("5mm"))]).unwrap();
    assert_eq!(w.project.journal().len(), count + 1);
    assert_eq!(w.frames().map(|f| f.x), [1500, 3600, 5000, 9000]);
    w.place(1, &[("dy", text("-2mm"))]).unwrap();
    assert_eq!(w.frames().map(|f| f.y), [800, 3500, 6400, 9004]);
    w.check_replay();
    let group = group.to_string();
    let ungroup = [GROUP, "--action", "ungroup", "--group", &group];
    assert_eq!(w.commit(&ungroup), obj([("group", CValue::Null)]));
    assert!(w.state().groups.is_empty());
    w.reject(&ungroup, "report.not_found");
    w.place(0, &[("dx", text("5mm"))]).unwrap();
    assert_eq!(w.frames().map(|f| f.x), [2000, 3600, 5000, 9000]);
    w.check_replay();
}

#[test]
fn snapping_uses_anchor_displacement_and_only_resizes_the_anchor() {
    let mut w = World::build();
    w.place(0, &[("x", text("10.35mm"))]).unwrap();
    w.place(1, &[("x", text("31.75mm"))]).unwrap();
    w.group_pair();
    // 10.35 + 1.25 snaps to 12.00, so the actual movement is 1.65 mm.
    w.place(0, &[("dx", text("1.25mm")), ("dw", text("2mm")), ("snap", CValue::Bool(true))]).unwrap();
    assert_eq!(w.frames().map(|f| f.x), [1200, 3340, 5000, 9000]);
    assert_eq!(w.frames().map(|f| f.w), [1200, 1000, 1000, 1000]);
    w.check_replay();
}

#[test]
fn group_move_is_atomic_when_a_peer_exceeds_the_frame_bound() {
    let mut w = World::build();
    w.place(1, &[("x", text("2000mm"))]).unwrap();
    w.group_pair();
    let before = w.project.clone();
    let error = w.place(0, &[("dx", text("0.01mm"))]).unwrap_err();
    assert_eq!((error.code(), error.field()), ("report.layout_invalid", Some("x")));
    assert_eq!(w.project, before);
}

#[test]
fn ac4_cross_page_selection_fails_without_a_write_or_id_draw() {
    let mut w = World::build();
    let other = w.add_page();
    w.place(1, &[("page", text(other)), ("x", text("31mm"))]).unwrap();
    let pair = w.selected(&[0, 1]);
    w.reject(&[GROUP, "--action", "group", "--blocks", &pair], "report.layout_invalid");
    w.reject(&[ALIGN, "--mode", "left", "--blocks", &pair], "report.layout_invalid");
    w.check_replay();
}

#[test]
fn ac5_every_stack_change_is_one_event_and_replays_exactly() {
    let mut w = World::build();
    let geometry = w.frames();
    let block = w.selected(&[3]);
    for (op, indices) in
        [("back", [3, 0, 1, 2]), ("forward", [0, 3, 1, 2]), ("front", [0, 1, 2, 3]), ("backward", [0, 1, 3, 2])]
    {
        let result = w.commit(&[ORDER, "--block", &block, "--op", op]);
        let expected = indices.map(|i| w.blocks[i]);
        assert_eq!(w.state().z_order[&w.page], expected);
        assert_eq!(get(&result, "z_order"), &CValue::Arr(expected.map(|b| text(b.uuid())).to_vec()));
        assert_eq!(w.frames(), geometry);
    }
}

#[test]
fn flow_ac4_invalid_header_counts_write_nothing() {
    let mut w = World::build();
    let block = w.selected(&[1]);
    for bad in ["-1", "4294967296", "03", "+1", "2.5"] {
        w.reject(
            &[BREAK, "--block", &block, "--mode", "continue_on_next_page", "--repeat-header-rows", bad],
            "report.layout_invalid",
        );
    }
}

#[test]
fn break_edit_only_updates_the_selected_rule_and_replays() {
    let mut w = World::build();
    w.group_pair();
    let block = w.selected(&[1]);
    w.commit(&[ORDER, "--block", &block, "--op", "front"]);
    let mut expected = w.state().clone();
    let result = w.commit(&[BREAK, "--block", &block, "--mode", "continue_on_next_page", "--repeat-header-rows", "2"]);
    let rule = BreakRule { mode: BreakMode::Continue, repeat_header_rows: 2 };
    assert_eq!(result, obj([("mode", text("continue_on_next_page")), ("repeat_header_rows", text("2"))]));
    expected.breaks.insert(w.blocks[1], rule);
    assert_eq!(w.state(), &expected);
    for (mode, name) in [(BreakMode::NewPageBefore, "new_page_before"), (BreakMode::KeepTogether, "keep_together")] {
        let result = w.commit(&[BREAK, "--block", &block, "--mode", name]);
        assert_eq!(result, obj([("mode", text(name)), ("repeat_header_rows", text("0"))]));
        expected.breaks.insert(w.blocks[1], BreakRule { mode, repeat_header_rows: 0 });
        assert_eq!(w.state(), &expected);
    }
}

#[test]
fn incompatible_flags_and_selections_are_not_committed() {
    let mut w = World::build();
    let pair = w.selected(&[0, 1]);
    let one = w.selected(&[0]);
    let missing = "019a9a9a-0000-7000-8000-00000000abcd";
    w.reject(&[ORDER, "--op", "back", "--block", missing], "report.not_found");
    w.reject(&[ALIGN, "--blocks", &pair, "--mode", "distribute-horizontal"], "report.layout_invalid");
    w.reject(&[GROUP, "--action", "group", "--blocks", &pair, "--group", missing], "report.bad_params");
    w.reject(&[ORDER, "--op", "front", "--block", &one, "--json"], "report.bad_params");
    w.reject(&[BREAK, "--block", &one, "--mode", "keep_together", "--dry-run", "--dry-run"], "report.bad_params");
    w.reject(&[ALIGN, "--blocks", &pair, "--mode", "left", "--mode", "right"], "report.bad_params");
    w.reject(&[ALIGN, "--blocks", &pair, "--mode", "left", "--unknown"], "report.bad_params");
}

#[test]
fn forged_edit_digests_stop_replay_at_the_first_changed_event() {
    let mut w = World::build();
    let pair = w.selected(&[0, 1]);
    let first_edit = w.project.journal().len();
    w.commit(&[ALIGN, "--blocks", &pair, "--mode", "left"]);
    w.group_pair();
    for field in ["report_digest", "layout_digest", "prior_frames_digest", "frames_digest"] {
        let mut events = w.project.journal().to_vec();
        let CValue::Obj(event) = &mut events[first_edit] else { panic!("expected edit event") };
        event.insert(field.to_owned(), text(format!("sha256:{}", "a".repeat(64))));
        let replay = replay_exact(&events, &w.kinds, w.project_id);
        assert_eq!((replay.outcome, replay.first_mismatch), (ReplayOutcome::Divergent, Some(first_edit)));
    }
    let mut events = w.project.journal().to_vec();
    let CValue::Obj(event) = &mut events[first_edit] else { panic!("expected edit event") };
    let Some(CValue::Obj(params)) = event.get_mut("params") else { panic!("expected edit params") };
    params.insert("mode".into(), text("right"));
    let replay = replay_exact(&events, &w.kinds, w.project_id);
    assert_eq!((replay.outcome, replay.first_mismatch), (ReplayOutcome::Divergent, Some(first_edit)));
}

#[test]
fn replay_cannot_reinterpret_a_group_delta_as_an_absolute_move() {
    let mut w = World::build();
    let CValue::Obj(absolute) = w.project.journal().last().unwrap() else { panic!("expected frame event") };
    assert_eq!(absolute.get("type"), Some(&text(MOVE_BLOCK_LAYOUT)));
    assert!(!absolute.contains_key("grouped_delta"));
    w.check_replay();

    w.group_pair();
    let mut anchor_only = w.state().clone();
    let index = w.project.journal().len();
    w.place(0, &[("dx", text("5mm"))]).unwrap();
    assert_eq!(w.frames().map(|f| f.x), [1500, 3600, 5000, 9000]);
    let journal = w.project.journal();
    assert_eq!(journal.len(), index + 1);
    assert_eq!(get(&journal[index], "grouped_delta"), &CValue::Bool(true));
    w.check_replay();

    // Change only the digest to the valid one for moving B1 and leaving B2
    // behind. Replay must apply the recorded move before checking the digest.
    anchor_only.frames.insert(w.blocks[0], w.frames()[0]);
    let digest = anchor_only.digest().unwrap();
    let mut forged = journal.to_vec();
    let CValue::Obj(event) = &mut forged[index] else { panic!("expected frame event") };
    event.insert("frames_digest".into(), text(digest.as_str()));
    let replay = replay_exact(&forged, &w.kinds, w.project_id);
    assert_eq!((replay.outcome, replay.first_mismatch), (ReplayOutcome::Divergent, Some(index)));

    // Keep the genuine grouped digest and change only the move discriminator.
    for flag in [None, Some(CValue::Bool(false))] {
        let mut forged = journal.to_vec();
        let CValue::Obj(event) = &mut forged[index] else { panic!("expected frame event") };
        if let Some(value) = flag {
            event.insert("grouped_delta".into(), value);
        } else {
            event.remove("grouped_delta");
        }
        let replay = replay_exact(&forged, &w.kinds, w.project_id);
        assert_ne!(replay.outcome, ReplayOutcome::Identical);
        assert_eq!(replay.first_mismatch, Some(index));
    }
}
