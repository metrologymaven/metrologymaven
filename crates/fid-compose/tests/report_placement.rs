//! The page set-up and the block positions that a person sets are in the PDF, read back from the file.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/program.rs"]
mod program;

use fid_canon::CValue;
use fid_project::Uuid;
use fid_report::balloon::{auto_text::extract_pdf_page, sheet::SheetId};
use program::Computer;

const TABLE: &str = "characteristic,nominal,lower limit,upper limit,actual,unit\nBore,25,24.98,25.02,25.012,mm\n";

struct Shop {
    pc: Computer,
    report: String,
    page: String,
    /// The heading and the table of the template.
    blocks: Vec<String>,
}

/// A text in an answer; a number in the path is a place in a list.
fn text_at(v: &CValue, path: &[&str]) -> Option<String> {
    let step = |v: &CValue, key: &&str| match v {
        CValue::Obj(o) => o.get(*key).cloned(),
        CValue::Arr(a) => a.get(key.parse::<usize>().ok()?).cloned(),
        _ => None,
    };
    match path.iter().try_fold(v.clone(), |v, key| step(&v, key))? {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}

/// One text of a page: left edge and top edge in 0.01 mm, and the text.
type Word = (i64, i64, String);

impl Shop {
    fn new(name: &str) -> Shop {
        let pc = Computer::new(name);
        pc.write("parts.csv", TABLE);
        pc.create_project();
        let import = ["import", "results-csv", "--source", "root:src/parts.csv", "--source-software", "Spreadsheet"];
        pc.store(&[&import[..], &["--create-missing"]].concat());
        let made = pc.fid(&["report", "create-report", "--template", "char-table"]);
        let report = text_at(&made, &["report_id"]).unwrap();
        let page = text_at(&made, &["pages", "0", "page_id"]).unwrap();
        let mut shop = Shop { pc, report, page, blocks: vec![] };
        shop.blocks = shop.shown(0);
        assert_eq!(shop.blocks.len(), 2);
        shop
    }
    fn report(&self, command: &str, more: &[&str]) -> CValue {
        self.pc.fid(&[&["report", command, "--report", &self.report], more].concat())
    }
    /// The IDs of the blocks on a page of the stored report.
    fn shown(&self, page: usize) -> Vec<String> {
        let shown = self.report("show-report", &[]);
        let at = page.to_string();
        (0..).map_while(|i| text_at(&shown, &["pages", &at, "blocks", &i.to_string(), "id"])).collect()
    }
    fn export(&self, name: &str) -> CValue {
        self.pc.fid(&["report", "export-pdf", "--name", name])
    }
    fn bytes(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.pc.base.join("work").join(format!("{name}.pdf"))).unwrap()
    }
    fn pages(&self, name: &str) -> Vec<Vec<Word>> {
        let sheet = SheetId::new(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001)).unwrap();
        let bytes = self.bytes(name);
        let read = |page| extract_pdf_page(sheet, &bytes, page, false).ok();
        let word = |r: &fid_report::balloon::auto_text::TextRun| {
            (r.bbox.x0, r.bbox.y0, r.text.untrusted_value().as_str().to_owned())
        };
        (0..).map_while(|n| read(n).map(|p| p.map.runs.iter().map(word).collect())).collect()
    }
    fn media_boxes(&self, name: &str) -> Vec<(i64, i64)> {
        let bytes = self.bytes(name);
        let text = String::from_utf8_lossy(&bytes);
        let boxes = text.split("/MediaBox").skip(1).map(|rest| {
            let numbers = rest.split(['[', ']']).nth(1).unwrap().split_whitespace();
            let n: Vec<f64> = numbers.map(|n| n.parse().unwrap()).collect();
            // Points into millimetres.
            ((n[2] * 25.4 / 72.0).round() as i64, (n[3] * 25.4 / 72.0).round() as i64)
        });
        boxes.collect()
    }
}

fn find<'a>(pages: &'a [Vec<Word>], text: &str) -> (usize, &'a Word) {
    let found = pages.iter().enumerate().find_map(|(i, p)| Some((i, p.iter().find(|w| w.2.contains(text))?)));
    found.unwrap_or_else(|| panic!("no {text} in {pages:?}"))
}

#[test]
fn the_page_set_up_is_in_the_pdf() {
    let shop = Shop::new("place-page");
    shop.export("before");
    assert!(shop.media_boxes("before").iter().all(|b| *b == (210, 297)), "{:?}", shop.media_boxes("before"));
    shop.report("set-page-layout", &["--size", "A4", "--orientation", "landscape", "--margins", "20mm,20mm,20mm,50mm"]);
    let wrote = shop.export("after");
    assert!(shop.media_boxes("after").iter().all(|b| *b == (297, 210)), "{:?}", shop.media_boxes("after"));
    let pages = shop.pages("after");
    let (_, bore) = find(&pages, "Bore");
    assert!((5_000..5_300).contains(&bore.0), "{bore:?}");
    // The same report by its digest has the same pages, whatever is set afterwards.
    let digest = text_at(&wrote, &["report"]).unwrap();
    shop.report("set-page-layout", &["--size", "A3"]);
    shop.pc.fid(&["report", "export-html", "--resolved", &digest, "--name", "page"]);
    shop.pc.fid(&["report", "export-pdf", "--resolved", &digest, "--name", "again"]);
    assert_eq!(shop.bytes("again"), shop.bytes("after"));
}

#[test]
fn one_page_can_have_its_own_set_up() {
    let shop = Shop::new("place-own");
    let second = text_at(&shop.report("add-page", &[]), &["page_id"]).unwrap();
    shop.report("set-page-layout", &["--size", "A3", "--page", &second]);
    shop.export("a");
    let boxes = shop.media_boxes("a");
    assert_eq!((boxes[0], *boxes.last().unwrap()), ((210, 297), (297, 420)), "{boxes:?}");
}

#[test]
fn a_block_is_where_it_was_put() {
    let shop = Shop::new("place-block");
    let to = ["--x", "40mm", "--y", "100mm", "--w", "130mm", "--h", "60mm"];
    let table = shop.blocks[1].clone();
    shop.report("move-block-layout", &[&["--block", &table], &to[..]].concat());
    let wrote = shop.export("a");
    assert_eq!(text_at(&wrote, &["warnings", "0", "code"]), None, "{wrote:?}");
    let pages = shop.pages("a");
    // The body begins at 20 mm.
    let cell = pages.iter().enumerate().flat_map(|(i, p)| p.iter().map(move |w| (i, w)));
    let cell: Vec<_> = cell.filter(|(_, w)| w.2.contains("Bore") && w.1 > 12_000 && w.1 < 18_000).collect();
    let (page, bore) = *cell.first().unwrap_or_else(|| panic!("{pages:?}"));
    assert!((6_000..6_200).contains(&bore.0), "{bore:?}");
    // What stands before and after the results does not run into it.
    let sources = find(&pages, "As the source files state it").0;
    assert!(find(&pages, "Uncertainty was not evaluated").0 < page && page < sources, "{pages:?}");
}

#[test]
fn a_block_goes_to_another_page_and_stays_there() {
    let shop = Shop::new("place-move");
    let second = text_at(&shop.report("add-page", &[]), &["page_id"]).unwrap();
    let table = shop.blocks[1].clone();
    let to = ["--x", "0mm", "--y", "0mm", "--w", "170mm", "--h", "80mm"];
    shop.report("move-block-layout", &[&["--block", &table, "--page", &second], &to[..]].concat());
    assert_eq!((shop.shown(0), shop.shown(1)), (vec![shop.blocks[0].clone()], vec![table.clone()]));
    // The commands after it work on the moved block: a page that holds it is not empty.
    let (code, _) = shop.pc.try_fid(&["report", "remove-page", "--report", &shop.report, "--page", &second]);
    assert_ne!(code, 0);
    shop.report("move-block-layout", &["--block", &table, "--page", &shop.page, "--dx", "1mm"]);
    assert_eq!(shop.shown(0), shop.blocks);
    shop.pc.fid(&["journal", "undo"]);
    assert_eq!(shop.shown(1), [table]);
    shop.export("a");
    let pages = shop.pages("a");
    assert!(
        find(&pages, "Characteristic Table").0
            < pages.iter().rposition(|p| p.iter().any(|w| w.2.contains("Bore"))).unwrap()
    );
}

#[test]
fn a_rule_that_the_file_cannot_show_is_named() {
    let shop = Shop::new("place-break");
    shop.report("set-break-block-layout", &["--block", &shop.blocks[1], "--mode", "new_page_before"]);
    let wrote = shop.export("a");
    assert_eq!(text_at(&wrote, &["warnings", "0", "code"]).as_deref(), Some("report.layout_not_applied"), "{wrote:?}");
    assert_eq!(text_at(&wrote, &["warnings", "0", "block"]).as_deref(), Some(shop.blocks[1].as_str()));
}
