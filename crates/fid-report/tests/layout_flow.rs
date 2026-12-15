//! RPT.DESIGN.PLACE.FLOW AC-1..3 and AC-5. The fixtures describe synthetic
//! A4 reports in 0.01 mm. Expected intervals come directly from the specification.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_report::blocks::table::{ColumnSource, ColumnSpec, RowFilter, TableBlockKind, TablePayload};
use fid_report::doc::{Block, BlockId, KindRegistry, Report, Untrusted, MAX_PAGES};
use fid_report::layout::flow::{
    check_overflow, paginate, BreakMode, BreakRule, FlowWarning, MeasureError, Overflow, PagePlan, RowMeasure,
};
use fid_report::layout::frame::{BlockFrame, ReportFrames};
use fid_report::layout::page::{LayoutError, PageLayout, ReportLayout, DEFAULT_LAYOUT};

const OVERFLOW: &[u8] = include_bytes!("../../../fixtures/rpt/design/overflow_report/report.json");
const TABLE: &[u8] = include_bytes!("../../../fixtures/rpt/design/long_table/report.json");
const BODY: i64 = 24_700;

fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn field<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(map) = v else { panic!("missing {key}") };
    &map[key]
}

fn text(v: &CValue) -> &str {
    let CValue::Str(s) = v else { panic!("fixture string") };
    s
}

fn number(v: &CValue, key: &str) -> i64 {
    text(field(v, key)).parse().unwrap()
}

/// Build a real validated report with stable UUIDv7 IDs and table payloads.
fn report(title: &str, blocks_per_page: &[usize]) -> Report {
    let mut kinds = KindRegistry::new();
    kinds.register(Box::new(TableBlockKind)).unwrap();
    let columns = vec![ColumnSpec::new(ColumnSource::Id)];
    let table = TablePayload::new(columns, RowFilter::default(), None).unwrap();
    let mut seq = 0_u64;
    let mut id = || {
        seq += 1;
        CValue::Str(format!("019a9a9a-1111-7000-8000-{seq:012x}"))
    };
    let mut pages = Vec::new();
    for &count in blocks_per_page {
        let mut blocks = Vec::new();
        for _ in 0..count {
            blocks.push(obj([
                ("id", id()),
                ("kind", CValue::Str("table".into())),
                ("kind_version", CValue::Str("1".into())),
                ("payload", obj([("untrusted", CValue::Bool(true)), ("value", table.to_value())])),
            ]));
        }
        pages.push(obj([("id", id()), ("blocks", CValue::Arr(blocks))]));
    }
    let doc = obj([
        ("schema_version", CValue::Str("1".into())),
        ("id", id()),
        ("title", Untrusted::text(title).unwrap().to_value()),
        ("pages", CValue::Arr(pages)),
        ("template_ref", CValue::Null),
        ("retired_ids", CValue::Arr(vec![])),
    ]);
    Report::from_value(&doc, &kinds).unwrap()
}

struct Rows(Vec<i64>);

impl RowMeasure for Rows {
    fn rows(&self, block: &Block, width: i64) -> Result<Vec<i64>, MeasureError> {
        assert_eq!(block.kind().as_str(), "table");
        assert_eq!(width, 17_000);
        Ok(self.0.clone())
    }
}

struct Example {
    report: Report,
    layout: ReportLayout,
    frames: ReportFrames,
    block: BlockId,
    heights: Vec<i64>,
    fixture: CValue,
}

impl Example {
    fn read(bytes: &[u8]) -> Self {
        let fixture = parse(bytes).unwrap();
        let report = report(text(field(&fixture, "title")), &[1]);
        let block = report.pages()[0].blocks()[0].id();
        let mut layout = ReportLayout::default();
        layout.default_layout.header = number(&fixture, "header");
        layout.default_layout.footer = number(&fixture, "footer");
        assert_eq!(layout.default_layout.body().height, number(&fixture, "expected_body_height"));
        let mut frames = ReportFrames::default();
        frames.frames.insert(block, BlockFrame::from_value(field(&fixture, "frame")).unwrap());
        frames.breaks.insert(block, BreakRule::from_value(field(&fixture, "rule")).unwrap());
        let heights = vec![number(&fixture, "row_height"); usize::try_from(number(&fixture, "rows")).unwrap()];
        Self { report, layout, frames, block, heights, fixture }
    }

    fn run(&self) -> Result<PagePlan, LayoutError> {
        paginate(&self.report, &self.layout, &self.frames, &Rows(self.heights.clone()))
    }
}

#[test]
fn ac1_overflow_is_relative_to_the_body_and_names_the_live_block_and_page() {
    let mut ex = Example::read(OVERFLOW);
    let warnings = check_overflow(&ex.report, &ex.layout, &ex.frames);
    let page = ex.report.pages()[0].id();
    let block = ex.block;
    let bottom = number(&ex.fixture, "expected_bottom");
    assert_eq!(warnings, [Overflow { block, page, left: 0, right: 0, top: 0, bottom }]);
    assert_eq!(warnings[0].code(), text(field(&ex.fixture, "expected_warning")));
    assert_eq!(bottom, 250);
    ex.frames.frames.insert(block, BlockFrame { x: -34, y: -56, w: 17_035, h: BODY + 58 });
    let overflow = Overflow { block, page, left: 34, top: 56, right: 1, bottom: 2 };
    assert_eq!(check_overflow(&ex.report, &ex.layout, &ex.frames), [overflow]);
    ex.frames.frames.insert(block, BlockFrame { x: 0, y: 0, w: 17_000, h: BODY });
    assert!(check_overflow(&ex.report, &ex.layout, &ex.frames).is_empty());
}

#[test]
fn ac2_ac5_long_table_partitions_every_row_and_encodes_identically() {
    let ex = Example::read(TABLE);
    let plan = ex.run().unwrap();
    assert!(plan.warnings.is_empty());
    assert_eq!(plan.pages.len(), 3);
    let CValue::Arr(ranges) = field(&ex.fixture, "expected_rows_inclusive") else { panic!("rows") };
    let mut originals = Vec::new();
    for (i, page) in plan.pages.iter().enumerate() {
        assert_eq!(page.source_page, ex.report.pages()[0].id());
        assert_eq!(page.fragments.len(), 1);
        let f = &page.fragments[0];
        assert_eq!(f.block, ex.block);
        assert!(!f.clipped);
        assert_eq!(f.frame.y, 0);
        assert_eq!(f.frame.h, if i == 0 { 15_000 } else { BODY });
        assert_eq!(f.repeat_header_rows, if i == 0 { 0 } else { 2 });
        let inclusive = [f.rows.start + 1, f.rows.end].map(|n| CValue::Str(n.to_string()));
        assert_eq!(ranges[i], CValue::Arr(inclusive.to_vec()));
        originals.extend(f.rows.clone());
    }
    assert_eq!(originals, (0..120).collect::<Vec<_>>());
    let bytes = plan.to_canonical_bytes().unwrap();
    assert_eq!(bytes, ex.run().unwrap().to_canonical_bytes().unwrap());
    assert_eq!(parse(&bytes).unwrap(), plan.to_value());
}

#[test]
fn ac3_keep_together_moves_whole_and_warns_if_no_body_is_large_enough() {
    let mut ex = Example::read(TABLE);
    ex.frames.breaks.insert(ex.block, BreakRule { mode: BreakMode::KeepTogether, repeat_header_rows: 0 });
    ex.heights = vec![9_000, 9_000];
    let fits = ex.run().unwrap();
    assert!(fits.warnings.is_empty());
    assert_eq!(fits.pages.len(), 1);
    assert_eq!(fits.pages[0].fragments[0].rows, 0..2);
    assert_eq!(fits.pages[0].fragments[0].frame.h, BODY);
    ex.heights = vec![15_000, 15_000];
    let large = ex.run().unwrap();
    let [FlowWarning::BlockOverflow(warning)] = &large.warnings[..] else { panic!("missing overflow") };
    assert_eq!(warning.code(), "report.block_overflow");
    assert_eq!(warning.block, ex.block);
    assert_eq!(warning.bottom, 30_000 - BODY);
    assert_eq!(large.pages.len(), 2);
    assert_eq!(large.pages[0].fragments[0].rows, 0..1);
    assert_eq!(large.pages[0].fragments[0].frame.h, 15_000);
    assert_eq!(large.pages[1].fragments[0].rows, 1..2);
}

#[test]
fn keep_together_after_another_block_moves_the_whole_group_to_the_next_page() {
    let report = report("Two tables", &[2]);
    let blocks = report.pages()[0].blocks();
    let mut frames = ReportFrames::default();
    frames.frames.insert(blocks[0].id(), BlockFrame { x: 0, y: 0, w: 17_000, h: 18_000 });
    frames.frames.insert(blocks[1].id(), BlockFrame { x: 0, y: 19_000, w: 17_000, h: 5_000 });
    frames.breaks.insert(blocks[1].id(), BreakRule { mode: BreakMode::KeepTogether, repeat_header_rows: 0 });
    let plan = paginate(&report, &ReportLayout::default(), &frames, &Rows(vec![9_000, 9_000])).unwrap();
    assert!(plan.warnings.is_empty());
    assert_eq!(plan.pages.len(), 2);
    for (page, block) in plan.pages.iter().zip(blocks) {
        let [fragment] = &page.fragments[..] else { panic!("one complete table per page") };
        assert_eq!(fragment.block, block.id());
        assert_eq!(fragment.rows, 0..2);
        assert_eq!(fragment.frame.y, 0);
    }
}

#[test]
fn tall_rows_are_clipped_alone_and_do_not_discard_the_following_rows() {
    let mut ex = Example::read(TABLE);
    ex.heights = vec![500, 500, 1_000, BODY + 1, BODY + 2, 700];
    let plan = ex.run().unwrap();
    assert_eq!(plan.pages.len(), 4);
    assert_eq!(plan.warnings.len(), 2);
    for (i, row) in [3_u32, 4].into_iter().enumerate() {
        let [f] = &plan.pages[i + 1].fragments[..] else { panic!("row must be alone") };
        assert!(f.clipped);
        assert_eq!(f.rows, row..row + 1);
        assert_eq!(f.repeat_header_rows, 0);
        assert_eq!(f.frame.h, BODY);
        let warning = FlowWarning::RowTooTall {
            block: ex.block,
            page: ex.report.pages()[0].id(),
            row,
            height: ex.heights[row as usize],
        };
        assert_eq!(plan.warnings[i], warning);
        assert_eq!(warning.code(), "report.row_too_tall");
    }
    assert_eq!(plan.pages[3].fragments[0].rows, 5..6);
    assert_eq!(plan.pages[3].fragments[0].repeat_header_rows, 2);
    ex.heights = vec![i64::MAX];
    let single = ex.run().unwrap();
    assert_eq!(single.pages.len(), 1);
    assert!(single.pages[0].fragments[0].clipped);
}

#[test]
fn incomplete_or_obstructing_headers_do_not_prevent_progress() {
    let mut ex = Example::read(TABLE);
    ex.frames.frames.get_mut(&ex.block).unwrap().h = 500;
    ex.heights = vec![500, 500, BODY, 500];
    let plan = ex.run().unwrap();
    let runs: Vec<_> = plan
        .pages
        .iter()
        .flat_map(|p| &p.fragments)
        .map(|f| (f.rows.clone(), f.repeat_header_rows, f.clipped))
        .collect();
    assert_eq!(runs, [(0..1, 0, false), (1..2, 0, false), (2..3, 0, false), (3..4, 2, false)]);
    ex.heights = vec![600, 600];
    ex.frames.breaks.get_mut(&ex.block).unwrap().repeat_header_rows = u32::MAX;
    let shifted = ex.run().unwrap();
    assert_eq!(shifted.pages.len(), 1);
    assert_eq!(shifted.pages[0].fragments[0].rows, 0..2);
    assert_eq!(shifted.pages[0].fragments[0].repeat_header_rows, 0);
    ex.heights.clear();
    assert_eq!(ex.run().unwrap().pages[0].fragments[0].rows, 0..0);
}

#[test]
fn forced_break_preserves_z_order_page_overrides_and_an_empty_source_page() {
    let report = report("Two sheets", &[3, 0]);
    let page = &report.pages()[0];
    let a = page.blocks()[0].id();
    let b = page.blocks()[1].id();
    let c = page.blocks()[2].id();
    let mut layout = ReportLayout::default();
    layout.overrides.insert(page.id(), PageLayout { header: 1_000, ..DEFAULT_LAYOUT });
    let mut frames = ReportFrames::default();
    for id in [a, b, c] {
        frames.frames.insert(id, BlockFrame { x: 0, y: 100, w: 17_000, h: 500 });
    }
    frames.z_order.insert(page.id(), vec![b, a, c]);
    frames.breaks.insert(c, BreakRule { mode: BreakMode::NewPageBefore, repeat_header_rows: 0 });
    let plan = paginate(&report, &layout, &frames, &Rows(vec![500])).unwrap();
    assert_eq!(plan.pages.len(), 3);
    assert_eq!(plan.pages[0].fragments.iter().map(|f| f.block).collect::<Vec<_>>(), [b, a]);
    assert_eq!(plan.pages[1].source_page, page.id());
    assert_eq!(plan.pages[1].fragments[0].block, c);
    assert_eq!(plan.pages[1].fragments[0].frame, BlockFrame { x: 0, y: 0, w: 17_000, h: BODY });
    assert_eq!(plan.pages[2].source_page, report.pages()[1].id());
    assert!(plan.pages[2].fragments.is_empty());

    // Neither of the first two blocks fits a single row at its authored position.
    // The forced break belongs after both continuations. Only the intentional blank remains.
    let shifted = paginate(&report, &layout, &frames, &Rows(vec![501])).unwrap();
    assert_eq!(shifted.pages.len(), 4);
    assert!(shifted.pages[3].fragments.is_empty());
    let ids: Vec<_> = shifted.pages.iter().flat_map(|p| &p.fragments).map(|f| f.block).collect();
    assert_eq!(ids, [b, a, c]);
}

#[test]
fn visible_slice_shorter_than_the_minimum_authored_frame_still_fits_a_row() {
    let mut ex = Example::read(TABLE);
    ex.heights = vec![50];
    for (y, visible_y, top, bottom) in [(BODY - 50, BODY - 50, 0, 50), (-50, 0, 50, 0)] {
        let frame = BlockFrame { x: 0, y, w: 17_000, h: 100 };
        ex.frames.frames.insert(ex.block, frame);
        let plan = ex.run().unwrap();
        assert_eq!(plan.pages.len(), 1);
        let [f] = &plan.pages[0].fragments[..] else { panic!("one visible fragment") };
        assert_eq!(f.rows, 0..1);
        assert_eq!(f.frame, BlockFrame { y: visible_y, h: 50, ..frame });
        assert!(!f.clipped);
        let [FlowWarning::BlockOverflow(w)] = &plan.warnings[..] else { panic!("authored frame overflow") };
        assert_eq!((w.top, w.bottom), (top, bottom));
        assert_eq!(ex.frames.get(&ex.block), Some(frame));
    }
    ex.frames.frames.get_mut(&ex.block).unwrap().h = 50;
    assert_eq!(ex.run().unwrap_err().field(), Some("h"));
}

#[test]
fn body_bottom_limits_a_frame_and_the_checked_overflow_is_carried_into_the_plan() {
    struct TwoRows;
    impl RowMeasure for TwoRows {
        fn rows(&self, _: &Block, width: i64) -> Result<Vec<i64>, MeasureError> {
            assert_eq!(width, 15_000);
            Ok(vec![500, 500])
        }
    }
    let ex = Example::read(OVERFLOW);
    let warnings = check_overflow(&ex.report, &ex.layout, &ex.frames);
    let plan = paginate(&ex.report, &ex.layout, &ex.frames, &TwoRows).unwrap();
    assert_eq!(plan.warnings, [FlowWarning::BlockOverflow(warnings[0])]);
    let first = &plan.pages[0].fragments[0];
    assert_eq!(first.rows, 0..1);
    assert_eq!(first.frame.h, 750);
    let next = &plan.pages[1].fragments[0];
    assert_eq!(next.rows, 1..2);
    assert_eq!(next.frame, BlockFrame { x: 1_000, y: 0, w: 15_000, h: BODY });
}

#[test]
fn invalid_measurements_missing_frames_and_excess_pages_fail_without_a_partial_plan() {
    struct Failed;
    impl RowMeasure for Failed {
        fn rows(&self, block: &Block, _: i64) -> Result<Vec<i64>, MeasureError> {
            Err(LayoutError::NotFound(block.id().uuid()))
        }
    }
    let mut ex = Example::read(TABLE);
    let error = paginate(&ex.report, &ex.layout, &ex.frames, &Failed).unwrap_err();
    assert_eq!(error, LayoutError::NotFound(ex.block.uuid()));
    for heights in [vec![0], vec![1, i64::MIN], vec![i64::MAX, 1], vec![BODY; MAX_PAGES + 1]] {
        ex.heights = heights;
        assert_eq!(ex.run().unwrap_err().code(), "report.layout_invalid");
    }
    ex.frames.frames.get_mut(&ex.block).unwrap().x = i64::MIN;
    assert_eq!(ex.run().unwrap_err().field(), Some("x"));
    ex.frames.frames.clear();
    assert!(check_overflow(&ex.report, &ex.layout, &ex.frames).is_empty());
    assert_eq!(ex.run().unwrap_err(), LayoutError::LayoutInvalid { field: "frame", reason: "no_frame" });
    ex.layout.default_layout.header = i64::MAX;
    assert_eq!(ex.run().unwrap_err().field(), Some("header"));
}

#[test]
fn rule_is_a_strict_round_trip_for_canonical_unsigned_decimal_counts() {
    assert_eq!(BreakRule::default(), BreakRule { mode: BreakMode::Continue, repeat_header_rows: 0 });
    for mode in [BreakMode::Continue, BreakMode::NewPageBefore, BreakMode::KeepTogether] {
        let rule = BreakRule { mode, repeat_header_rows: u32::MAX };
        assert_eq!(BreakRule::from_value(&rule.to_value()).unwrap(), rule);
    }
    let mode = CValue::Str("continue_on_next_page".into());
    for s in ["-1", "+1", "01", "4294967296", "1.0", "", " 0"] {
        let value = obj([("mode", mode.clone()), ("repeat_header_rows", CValue::Str(s.into()))]);
        let error = BreakRule::from_value(&value).unwrap_err();
        assert_eq!(error.code(), "report.layout_invalid");
        assert_eq!(error.field(), Some("repeat_header_rows"));
    }
    for invalid in [
        CValue::Null,
        obj([("mode", mode.clone())]),
        obj([("mode", mode.clone()), ("repeat_header_rows", CValue::U64(1))]),
        obj([("mode", CValue::Str("other".into())), ("repeat_header_rows", CValue::Str("0".into()))]),
        obj([("mode", mode), ("repeat_header_rows", CValue::Str("0".into())), ("other", CValue::Null)]),
    ] {
        assert_eq!(BreakRule::from_value(&invalid).unwrap_err().code(), "report.layout_invalid");
    }
}
