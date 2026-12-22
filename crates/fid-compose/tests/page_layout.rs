//! Page setup and block placement of a report through the composed host and the `fid` program.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_canon::CValue::{self, Arr};
use lab::*;

/// A report with two pages and three text blocks on the first.
struct Doc {
    lab: Lab,
    report: String,
    pages: [String; 2],
    blocks: Vec<String>,
}

const EMPTY: &str = r#"{"schema":"text_block@1","runs":[]}"#;

fn project_id(folder: &std::path::Path) -> String {
    let store = fid_store::Store::open(folder, fid_store::OpenMode::Read).unwrap();
    store.location().uuid().to_owned()
}

impl Doc {
    fn new(name: &str) -> Doc {
        let lab = Lab::new(name);
        let make = |command: &str, args: &[(&str, CValue)], id: &str| text_at(&lab.ok(command, args), &[id]).unwrap();
        let project = project_id(&lab.0.join("p"));
        let report = make("report.create_report@1", &[("project", s(&project)), ("title", s("R"))], "report_id");
        let page = || make("report.add_page@1", &[("report", s(&report))], "page_id");
        let pages = [page(), page()];
        let add = || {
            let payload = fid_canon::parse(EMPTY.as_bytes()).unwrap();
            let args = [("report", s(&report)), ("page", s(&pages[0])), ("kind", s("text")), ("payload", payload)];
            make("report.add_block@1", &args, "block_id")
        };
        let blocks = (0..3).map(|_| add()).collect();
        Doc { lab, report, pages, blocks }
    }

    fn with<'a>(&self, args: &[(&'a str, CValue)]) -> Vec<(&'a str, CValue)> {
        [&[("report", s(&self.report))], args].concat()
    }

    fn ok(&self, command: &str, args: &[(&str, CValue)]) -> CValue {
        self.lab.ok(command, &self.with(args))
    }

    fn refused(&self, command: &str, args: &[(&str, CValue)]) -> String {
        self.lab.refused(command, &self.with(args))
    }

    fn block(&self, n: usize) -> (&'static str, CValue) {
        ("block", s(&self.blocks[n]))
    }

    fn place(&self, n: usize, x: &str, y: &str) -> CValue {
        let args = [self.block(n), ("x", s(x)), ("y", s(y)), ("w", s("30mm")), ("h", s("10mm"))];
        self.ok("report.move_block_layout@1", &args)
    }
}

fn ids(ids: &[&String]) -> CValue {
    Arr(ids.iter().map(|id| s(id)).collect())
}

#[test]
fn a_page_setup_is_kept_for_the_report_and_for_one_page() {
    let d = Doc::new("layout-page");
    let size = |shown: &CValue, page: &str| {
        let pages = list(shown, &["pages"]);
        let page = pages.iter().find(|p| text_at(p, &["page_id"]).as_deref() == Some(page)).unwrap();
        (text_at(page, &["size"]).unwrap(), text_at(page, &["page_width"]).unwrap())
    };
    assert_eq!(size(&d.ok("report.show_page_layout@1", &[]), &d.pages[0]), ("A4".into(), "21000".into()));
    d.ok("report.set_page_layout@1", &[("size", s("A3")), ("orientation", s("landscape"))]);
    d.ok("report.set_page_layout@1", &[("size", s("Letter")), ("page", s(&d.pages[1]))]);
    let shown = d.ok("report.show_page_layout@1", &[]);
    assert_eq!(size(&shown, &d.pages[0]), ("A3".into(), "42000".into()));
    assert_eq!(size(&shown, &d.pages[1]).0, "Letter");
    // No body is left between these margins, and this page is in no report.
    let why = d.refused("report.set_page_layout@1", &[("size", s("A4")), ("margins", s("140mm,10mm,140mm,10mm"))]);
    assert!(why.contains("report.layout_invalid"), "{why}");
    let why = d.refused("report.set_page_layout@1", &[("size", s("A4")), ("page", s(&d.report))]);
    assert!(why.contains("report.not_found"), "{why}");
    // The document may change afterwards.
    d.ok("report.remove_page@1", &[("page", s(&d.pages[1]))]);
    let left = d.ok("report.show_page_layout@1", &[]);
    assert!(!list(&left, &["pages"]).iter().any(|p| at(p, &["page_id"]) == &s(&d.pages[1])));
    d.lab.ok("journal.undo@1", &[]);
    d.lab.ok("journal.undo@1", &[]);
    assert_eq!(size(&d.ok("report.show_page_layout@1", &[]), &d.pages[1]).0, "A3");
}

#[test]
fn blocks_are_placed_aligned_grouped_ordered_and_broken() {
    let d = Doc::new("layout-blocks");
    let [a, b, c] = [&d.blocks[0], &d.blocks[1], &d.blocks[2]];
    d.place(0, "10mm", "0mm");
    d.place(1, "25.40mm", "20mm");
    d.place(2, "50mm", "60mm");
    let left = [("blocks", ids(&[a, b, c])), ("mode", s("left"))];
    let aligned = d.ok("report.align_block_layout@1", &left);
    assert_eq!(text_at(&aligned, &["frames", b, "x"]).as_deref(), Some("1000"));
    let made = d.ok("report.group_block_layout@1", &[("action", s("group")), ("blocks", ids(&[a, b]))]);
    let group = text_at(&made, &["group"]).unwrap();
    // The frames of the steps before are still there, and the group moves as one.
    d.ok("report.move_block_layout@1", &[d.block(0), ("dx", s("5mm"))]);
    let same = d.ok("report.move_block_layout@1", &[d.block(1), ("dy", s("1mm"))]);
    assert_eq!(text_at(&same, &["x"]).as_deref(), Some("1500"));
    assert_eq!(text_at(&same, &["y"]).as_deref(), Some("2100"));
    d.ok("report.group_block_layout@1", &[("action", s("ungroup")), ("group", s(&group))]);
    let front = d.ok("report.order_block_layout@1", &[d.block(0), ("op", s("front"))]);
    assert_eq!(at(&front, &["z_order"]), &ids(&[b, c, a]));
    let back = d.ok("report.order_block_layout@1", &[d.block(2), ("op", s("back"))]);
    assert_eq!(at(&back, &["z_order"]), &ids(&[c, b, a]));
    let rule = [d.block(0), ("mode", s("keep_together")), ("repeat_header_rows", s("2"))];
    d.ok("report.set_break_block_layout@1", &rule);
    // All kinds of state are read back, also after a block is gone.
    d.ok("report.remove_block@1", &[d.block(2)]);
    d.ok("report.order_block_layout@1", &[d.block(1), ("op", s("front"))]);
    let snapped = d.ok("report.move_block_layout@1", &[d.block(0), ("dx", s("0.35mm")), ("snap", CValue::Bool(true))]);
    assert_eq!(text_at(&snapped, &["x"]).as_deref(), Some("1500"));
    let why = d.refused("report.move_block_layout@1", &[d.block(2), ("dx", s("1mm"))]);
    assert!(why.contains("report.not_found"), "{why}");
}

/// What would change the document itself is refused with a reason, and writes nothing.
#[test]
fn what_changes_the_document_is_refused_with_a_reason() {
    let d = Doc::new("layout-refuse");
    d.place(0, "0mm", "0mm");
    let why = d.refused("report.move_block_layout@1", &[d.block(0), ("page", s(&d.pages[1])), ("x", s("1mm"))]);
    assert!(why.contains("cannot be moved to another page yet"), "{why}");
    // The page it is on already is no other page.
    d.ok("report.move_block_layout@1", &[d.block(0), ("page", s(&d.pages[0])), ("x", s("1mm"))]);
    let sheet = fid_canon::parse(format!(r#"{{"sheet":"{}"}}"#, d.report).as_bytes()).unwrap();
    let mut drawing = vec![d.block(0)];
    if let CValue::Obj(sheet) = sheet {
        drawing.push(("sheet", sheet["sheet"].clone()));
    }
    let why = d.refused("report.set_drawing_balloon@1", &drawing);
    assert!(why.contains("cannot be set yet"), "{why}");
}

#[test]
fn the_program_sets_a_page_and_places_a_block() {
    #[path = "common/program.rs"]
    mod program;
    let pc = program::Computer::new("layout-fid");
    let (_, made) = pc.try_fid(&["project", "create-project", "--target", "root:work/p", "--label", "P"]);
    let project = text_at(&made.result.unwrap(), &["namespace"]).unwrap();
    // `--project` names the project of the call, so this one is given as JSON.
    let params = format!(r#"{{"project":"{project}","title":"R"}}"#);
    let made = pc.fid_with(&["report", "create-report"], &params);
    let report = text_at(&made, &["report_id"]).unwrap();
    let page = text_at(&pc.fid(&["report", "add-page", "--report", &report]), &["page_id"]).unwrap();
    let block =
        pc.fid(&["report", "add-block", "--report", &report, "--page", &page, "--kind", "text", "--payload", EMPTY]);
    let block = text_at(&block, &["block_id"]).unwrap();
    let set = ["report", "set-page-layout", "--report", &report, "--size", "A3"];
    pc.fid(&[&set[..], &["--dry-run"]].concat());
    let shown = pc.fid(&["report", "show-page-layout", "--report", &report]);
    assert_eq!(at(&shown, &["pages", "0", "size"]), &s("A4"));
    pc.fid(&set);
    let shown = pc.fid(&["report", "show-page-layout", "--report", &report]);
    assert_eq!(at(&shown, &["pages", "0", "size"]), &s("A3"));
    let to = ["report", "move-block-layout", "--report", &report, "--block", &block];
    let moved = pc.fid(&[&to[..], &["--x", "10mm", "--y", "5mm", "--w", "40mm", "--h", "20mm"]].concat());
    assert_eq!(text_at(&moved, &["x"]).as_deref(), Some("1000"));
    let moved = pc.fid(&[&to[..], &["--dx", "1in"]].concat());
    assert_eq!(text_at(&moved, &["x"]).as_deref(), Some("3540"));
    let (code, why) =
        pc.try_fid(&["report", "order-block-layout", "--report", &report, "--block", &page, "--op", "front"]);
    assert_ne!(code, 0);
    assert!(why.error.unwrap().message.contains("report.not_found"));
}
