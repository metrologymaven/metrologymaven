//! `RPT.OUTPUT.PDF.LAYOUT`. The documents are compiled in, so the same tests run on x86-64, ARM64 and
//! wasm32. All of them check [`sound`], which knows nothing of how the pages were made.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_report_pdf::layout::{lay_out, Item, LaidPage, Layout, LayoutError, PageSetup, Rect, Setup, MAX_PAGES};
use fid_report_pdf::text::{DefaultStyle, FontSet};

const BRACKET: &str = include_str!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
const GOLDEN: &str = include_str!("../../../fixtures/rpt/output/layout/bracket_3stage.layout.json");

/// The body of the default page, in micrometres.
const BODY: Rect = Rect { x: 20_000, y: 20_000, width: 170_000, height: 257_000 };

fn laid(report: &str, setup: &Setup) -> Result<Layout, LayoutError> {
    lay_out(&parse(report.as_bytes()).unwrap(), setup, &FontSet::bundled().unwrap())
}

fn lay(report: &str) -> Layout {
    let layout = laid(report, &Setup::default()).unwrap();
    sound(&layout, &PageSetup::default());
    layout
}

/// A report of these pages, each a list of blocks.
fn report(pages: &[&[String]]) -> String {
    let page = |(i, blocks): (usize, &&[String])| format!(r#"{{"id":"page-{i}","blocks":[{}]}}"#, blocks.join(","));
    let pages: Vec<String> = pages.iter().enumerate().map(page).collect();
    format!(r#"{{"schema":"resolved_report@1","digest":"sha256:d1","pages":[{}]}}"#, pages.join(","))
}

fn block(id: &str, kind: &str, payload: &str) -> String {
    format!(r#"{{"id":"{id}","kind":"{kind}","frame":null,"payload":{payload}}}"#)
}

fn framed(id: &str, [x, y, width, height]: [i64; 4], text: &str) -> String {
    let frame = format!(r#"{{"x":"{x}","y":"{y}","width":"{width}","height":"{height}"}}"#);
    words(id, text).replace(r#""frame":null"#, &format!(r#""frame":{frame}"#))
}

/// A text block.
fn words(id: &str, text: &str) -> String {
    block(id, "text", &format!(r#"{{"schema":"resolved_text@1","runs":[{{"kind":"literal","text":"{text}"}}]}}"#))
}

/// A table of texts.
fn table(id: &str, titles: &[&str], rows: &[Vec<String>]) -> String {
    let list = |cells: Vec<String>| format!("[{}]", cells.join(","));
    let titles = list(titles.iter().map(|t| format!("\"{t}\"")).collect());
    let cell = |t: &String| format!(r#"{{"kind":"text","text":"{t}"}}"#);
    let rows = list(rows.iter().map(|r| list(r.iter().map(cell).collect())).collect());
    block(id, "table", &format!(r#"{{"schema":"resolved_table@1","header":{titles},"rows":{rows}}}"#))
}

/// A value of this text, with a unit, and markers and labels if there are any.
fn value(display: &str, unit: &str, markers: &[&str], labels: &[&str]) -> String {
    let markers: Vec<String> = markers.iter().map(|m| format!(r#"{{"key":"k","text":"{m}"}}"#)).collect();
    let labels: Vec<String> = labels.iter().map(|l| format!("\"{l}\"")).collect();
    format!(
        r#"{{"canonical":"?","display":"{display}","unit":"{unit}","markers":[{}],"labels":[{}]}}"#,
        markers.join(","),
        labels.join(",")
    )
}

/// The texts of a page with where they start, in the order in which they are drawn.
fn texts(page: &LaidPage) -> Vec<(i64, i64, String)> {
    let line = |item: &Item| match item {
        Item::Line { x, y, runs } => Some((*x, *y, runs.iter().map(|r| r.text.as_str()).collect())),
        Item::Rule(_) => None,
    };
    page.boxes.iter().flat_map(|b| &b.items).filter_map(line).collect()
}

fn shown(page: &LaidPage) -> Vec<String> {
    texts(page).into_iter().map(|t| t.2).collect()
}

/// Whether nothing is outside of the page's margins or of its box, and no two texts touch.
fn sound(layout: &Layout, setup: &PageSetup) {
    let (right, bottom) = ((setup.width - setup.right) * 10, (setup.height - setup.bottom) * 10);
    for page in &layout.pages {
        assert_eq!((page.width, page.height), (setup.width * 10, setup.height * 10));
        let mut taken: Vec<Rect> = Vec::new();
        for b in &page.boxes {
            let r = b.rect;
            assert!(b.clip || (r.x >= setup.left * 10 && r.y >= setup.top * 10), "{r:?}");
            assert!(b.clip || (r.x + r.width <= right && r.y + r.height <= bottom), "{r:?}");
            for item in b.items.iter().filter(|_| !b.clip) {
                let of_item = match item {
                    Item::Rule(rule) => *rule,
                    Item::Line { x, y, runs } => {
                        let (size, width) = (runs[0].size_um, runs.iter().map(|r| r.advance_um()).sum());
                        Rect { x: *x, y: y - size * 4 / 5, width, height: size }
                    }
                };
                assert!(of_item.x >= r.x && of_item.x + of_item.width <= r.x + r.width, "{of_item:?} in {r:?}");
                assert!(of_item.y >= r.y && of_item.y + of_item.height <= r.y + r.height, "{of_item:?} in {r:?}");
                let apart = |t: &Rect| {
                    t.x + t.width <= of_item.x
                        || of_item.x + of_item.width <= t.x
                        || t.y + t.height <= of_item.y
                        || of_item.y + of_item.height <= t.y
                };
                // Comparing with the last few hundred is enough, because pages are filled downwards.
                assert!(taken.iter().rev().take(400).all(apart), "{of_item:?}");
                taken.push(of_item);
            }
        }
    }
}

/// AC-1: the bracket report gives the recorded list. After a change that is meant, set `FID_BLESS` to
/// record it anew.
#[test]
fn ac1_the_bracket_report_gives_the_recorded_list() {
    let layout = lay(BRACKET);
    let bytes = layout.to_canonical_bytes().unwrap();
    if std::env::var_os("FID_BLESS").is_some() {
        std::fs::write("../../fixtures/rpt/output/layout/bracket_3stage.layout.json", &bytes).unwrap();
        return;
    }
    assert!(bytes == GOLDEN.trim_end().as_bytes(), "the list has changed");
    assert_eq!(layout.warnings, []);
}

/// The members `key` of `v` at any depth.
fn all<'a>(v: &'a CValue, key: &str, found: &mut Vec<&'a CValue>) {
    match v {
        CValue::Obj(o) => {
            for (k, v) in o {
                if k == key {
                    found.push(v);
                }
                all(v, key, found);
            }
        }
        CValue::Arr(items) => items.iter().for_each(|v| all(v, key, found)),
        _ => {}
    }
}

/// Every value of the bracket report is there as often as in the report, with its digits and its unit, and
/// every page says what the labels of its values are.
#[test]
fn every_value_is_shown_with_its_labels() {
    let layout = lay(BRACKET);
    let parsed = parse(BRACKET.as_bytes()).unwrap();
    let (mut displays, mut labels) = (Vec::new(), Vec::new());
    all(&parsed, "display", &mut displays);
    all(&parsed, "labels", &mut labels);
    let string = |v: &CValue| match v {
        CValue::Str(s) => s.clone(),
        _ => panic!("{v:?}"),
    };
    let mut expected: Vec<String> = displays.iter().map(|v| format!("{} mm", string(v))).collect();
    let all_shown: Vec<String> = layout.pages.iter().flat_map(shown).collect();
    let digits = |t: &&String| t.contains(" mm");
    let mut found: Vec<String> =
        all_shown.iter().filter(digits).map(|t| t.split(" [").next().unwrap().to_owned()).collect();
    expected.sort_unstable();
    found.sort_unstable();
    assert_eq!(found.len(), 500);
    assert_eq!(found, expected);
    for page in &layout.pages {
        let text = shown(page).join(" ");
        for label in labels.iter().flat_map(|l| match l {
            CValue::Arr(items) => items.iter().map(string).collect::<Vec<_>>(),
            _ => panic!(),
        }) {
            assert!(text.contains(&label), "{label}");
        }
    }
}

/// AC-2, AC-6: every page of a long table starts with its titles, and the footer counts the pages. The
/// fields are known only after everything has its place.
#[test]
fn ac2_every_page_has_the_titles_and_its_number() {
    let rows: Vec<Vec<String>> = (1..=500).map(|i| vec![format!("R{i}"), format!("text of row {i}")]).collect();
    let field = |name| format!(r#"{{"kind":"page_placeholder","field":"{name}"}}"#);
    let literal = |text| format!(r#"{{"kind":"literal","text":"{text}"}}"#);
    let chrome = |id, kind, runs: &[String]| {
        block(id, kind, &format!(r#"{{"schema":"resolved_text@1","runs":[{}]}}"#, runs.join(",")))
    };
    let footer = chrome("f", "footer", &[literal("Page "), field("page_number"), literal(" of "), field("page_count")]);
    let digest = r#"{"kind":"page_text","field":"resolved_report_digest","text":"sha256:00"}"#.to_owned();
    let header = chrome("h", "header", &[literal("Report "), digest]);
    let first = [footer, table("t", &["No.", "Text"], &rows), header];
    let layout = lay(&report(&[&first, &[words("w", "no footer here")]]));
    let count = layout.pages.len();
    assert_eq!(count, 11);
    let mut seen = Vec::new();
    for (i, page) in layout.pages[..count - 1].iter().enumerate() {
        let texts = shown(page);
        assert_eq!(texts[..2], ["No.", "Text"]);
        assert_eq!(texts[texts.len() - 2..], ["Report sha256:d1".to_owned(), format!("Page {} of {count}", i + 1)]);
        seen.extend(texts.into_iter().filter(|t| t.starts_with('R') && !t.starts_with("Report")));
        // The header is at the top margin, the footer at the bottom one, and the table between them.
        let rects: Vec<Rect> = page.boxes.iter().map(|b| b.rect).collect();
        assert_eq!(rects[1].y, 20_000);
        assert_eq!(rects[0].y, rects[1].y + rects[1].height + 3_000);
        assert!(rects[0].y + rects[0].height + 3_000 <= rects[2].y);
        assert_eq!(rects[2].y + rects[2].height, 277_000);
    }
    let expected: Vec<String> = rows.iter().map(|r| r[0].clone()).collect();
    assert_eq!(seen, expected);
    assert_eq!(shown(&layout.pages[count - 1]), ["no footer here"]);

    // With areas of its own the header is in them, and the body keeps clear of them.
    let mut setup = Setup::default();
    setup.pages.insert("page-0".into(), PageSetup { header: 2_000, footer: 3_000, ..PageSetup::default() });
    let layout = laid(&report(&[&first, &[words("w", "x")]]), &setup).unwrap();
    sound(&layout, &PageSetup::default());
    let tops: Vec<i64> = layout.pages[0].boxes.iter().map(|b| b.rect.y).collect();
    assert_eq!(tops, [40_000, 20_000, 250_000]);
}

/// AC-3: columns that do not fit next to each other come in groups, each with the first column in front.
#[test]
fn ac3_a_wide_table_comes_in_groups_of_columns() {
    let titles: Vec<String> = (0..12).map(|i| format!("T{i}")).collect();
    let row = |r: i32| (0..12).map(|c| format!("r{r}c{c} and some more text")).collect::<Vec<_>>();
    let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
    let layout = lay(&report(&[&[table("t", &titles, &[row(0), row(1)])]]));
    let texts = texts(&layout.pages[0]);
    let mut groups: Vec<Vec<&str>> = Vec::new();
    let mut last = i64::MIN;
    for (_, y, text) in texts.iter().filter(|t| t.2.starts_with('T')) {
        if *y != last {
            groups.push(Vec::new());
        }
        last = *y;
        groups.last_mut().unwrap().push(text);
    }
    assert_eq!(
        groups,
        [&["T0", "T1", "T2", "T3", "T4"][..], &["T0", "T5", "T6", "T7", "T8"], &["T0", "T9", "T10", "T11"]]
    );
    // There is a gap between two groups.
    let items = &layout.pages[0].boxes[0].items;
    let gaps = items.windows(2).filter_map(|pair| match pair {
        [Item::Rule(rule), Item::Line { y, runs, .. }] if runs[0].text == "T0" => Some(y - rule.y),
        _ => None,
    });
    assert!(gaps.clone().count() == 2 && gaps.clone().all(|g| g > 3_000 + 2_646), "{:?}", gaps.collect::<Vec<_>>());
    // Each cell is there once, and those of the first column once in each group.
    for (cell, times) in [("r1c0 and", 3), ("r0c11 and", 1), ("r1c5 and", 1)] {
        assert_eq!(texts.iter().filter(|t| t.2.starts_with(cell)).count(), times, "{cell}");
    }
}

/// Two columns that cannot be next to each other as they are get narrower, and a table without rows shows
/// its titles.
#[test]
fn columns_get_narrower_if_they_must() {
    let rows = [vec!["x".repeat(150), "y".repeat(150)]];
    let texts = shown(&lay(&report(&[&[table("t", &["A", "B"], &rows)]])).pages[0]);
    for c in ["x", "y"] {
        assert_eq!(texts.iter().filter(|t| t.starts_with(c)).map(String::len).sum::<usize>(), 150);
    }
    let layout = lay(&report(&[&[table("t", &["A", "B"], &[])]]));
    assert_eq!(shown(&layout.pages[0]), ["A", "B"]);
}

/// AC-4: a text and a row that are higher than a page go on on the next one, and nothing is lost.
#[test]
fn ac4_what_is_higher_than_a_page_goes_on() {
    let long: Vec<String> = (0..9_000).map(|i| format!("w{i}")).collect();
    let long = long.join(" ");
    let layout = lay(&report(&[&[words("a", &long)]]));
    assert!(layout.pages.len() > 2);
    let lines: Vec<String> = layout.pages.iter().flat_map(shown).collect();
    assert_eq!(lines.join(" "), long);
    // Each line is as long as it can be: the next word would not have fitted.
    let fonts = FontSet::bundled().unwrap();
    let font = fonts.default_style(DefaultStyle::Body).unwrap();
    for pair in lines.windows(2) {
        let more = format!("{} {}", pair[0], pair[1].split(' ').next().unwrap());
        assert!(fonts.shape(font, &more, 3_528).unwrap().advance_um() > BODY.width, "{more}");
    }

    let rows = [vec!["before".into(), "x".into()], vec!["tall".into(), long.clone()], vec!["after".into(), "y".into()]];
    let layout = lay(&report(&[&[table("t", &["A", "B"], &rows)]]));
    assert!(layout.pages.len() > 2);
    let mut tall = Vec::new();
    for page in &layout.pages {
        let shown = shown(page);
        assert_eq!(shown[..2], ["A", "B"]);
        tall.extend(shown.into_iter().filter(|t| t.starts_with('w')));
    }
    assert_eq!(tall.join(" "), long);
    assert_eq!(layout.warnings, []);

    // Also where the last line leaves hardly any room for the ruled line under it, or none.
    let tall = |n: usize| table("t", &["A"], &[vec![vec!["x"; n].join("\\n")]]);
    let mut setup = Setup::default();
    for more in (0..360).step_by(5) {
        setup.default.height = 29_700 + more;
        for n in 69..=71 {
            let layout = laid(&report(&[&[tall(n)]]), &setup).unwrap();
            sound(&layout, &setup.default);
            assert_eq!(layout.pages.iter().flat_map(shown).filter(|t| t == "x").count(), n);
        }
    }

    // A word that is wider than its line is broken between two characters.
    let word = "x".repeat(400);
    assert_eq!(shown(&lay(&report(&[&[words("a", &word)]])).pages[0]).concat(), word);
    // Line ends are kept, also two in a row, and so are the spaces in front of a line.
    let layout = lay(&report(&[&[words("a", "one\\r\\n\\n  two ")]]));
    let lines = texts(&layout.pages[0]);
    assert_eq!(lines.iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["one", "  two"]);
    assert_eq!(lines[1].1 - lines[0].1, 2 * 4_800);
}

/// Rows that belong together stay together, and a heading stays with what comes after it.
#[test]
fn what_belongs_together_is_not_torn_apart() {
    let stage = |m| format!(r#"{{"stage_id":"s","measured":{m},"deviation":null,"uncertainty":null,"decision":null}}"#);
    let row = |i: i32| {
        let cell = stage(value(&format!("{i}.0"), "mm", &[], &[]));
        format!(r#"{{"name":"C{i}","characteristic_id":"id","nominal":null,"cells":[{cell}]}}"#)
    };
    let rows: Vec<String> = (0..60).map(row).collect();
    let of_stages = format!(r#"{{"schema":"resolved_table@1","stages":["s"],"rows":[{}]}}"#, rows.join(","));
    let heading = r#"{"schema":"resolved_text@1","key":"a.heading","text":"Heading"}"#;
    let blocks = |lines: usize| {
        [words("w", &"x\\n".repeat(lines)), block("h", "text", heading), block("t", "table", &of_stages)]
    };
    for lines in 20..60 {
        let layout = lay(&report(&[&blocks(lines)]));
        for page in &layout.pages {
            let texts = shown(page);
            let of = |t: &str| texts.iter().filter(|s| *s == t).count();
            assert_eq!(of("Measured"), of("Decision"), "{lines}");
            assert!(of("Heading") == 0 || of("Measured") > 0, "{lines}");
        }
    }
}

/// AC-5: a block with a frame is at its frame, counted from the corner of the body, on the first page.
#[test]
fn ac5_a_frame_is_placed_exactly() {
    let blocks = [
        words("flow", &"x\\n".repeat(80)),
        framed("f", [1_234, 567, 5_000, 1_000], "in its frame"),
        framed("g", [-500, 0, 2_000, 479], "hidden"),
        framed("h", [0, 0, 2_000, 480], "seen"),
    ];
    let layout = laid(&report(&[&blocks]), &Setup::default()).unwrap();
    assert_eq!(layout.pages.len(), 2);
    let frames: Vec<_> = layout.pages[0].boxes[1..].iter().map(|b| (b.block.as_str(), b.clip, b.rect)).collect();
    let rect = |x, y, width, height| Rect { x, y, width, height };
    let expected = [
        ("f", true, rect(32_340, 25_670, 50_000, 10_000)),
        ("g", true, rect(15_000, 20_000, 20_000, 4_790)),
        ("h", true, rect(20_000, 20_000, 20_000, 4_800)),
    ];
    assert_eq!(frames, expected);
    // The flow takes no notice of the frames.
    assert_eq!(layout.pages[0].boxes[0].rect.y, BODY.y);
    assert_eq!(texts(&layout.pages[0]).iter().find(|t| t.2 == "in its frame").unwrap().0, 32_340);
    let bytes = String::from_utf8(layout.to_canonical_bytes().unwrap()).unwrap();
    assert!(bytes.ends_with(r#""schema":"page_layout@1","warnings":[{"code":"report.block_overflow","detail":"g"}]}"#));
}

/// A value has its unit and its markers next to it, and each set of labels has a sign of its own.
#[test]
fn values_have_their_units_markers_and_signs() {
    let cell = |v: String| format!(r#"{{"kind":"value","value":{v}}}"#);
    let uncertainty = |v: String| format!(r#"{{"kind":"uncertainty","class":"UEC-1","value":{v}}}"#);
    let outcome = r#"{"kind":"outcome","outcome":{"labels":["L1"],"rule":"dr:x@1","text":"does not conform"}}"#;
    let runs = [
        cell(value("1,250", "mm", &[], &[])),
        cell(value("0.5", "1", &["rounds to the limit", "two"], &["L1"])),
        uncertainty(value("3", "um", &[], &["L1", "UEC-1"])),
        uncertainty(value("4", "um", &[], &["L1"])),
        uncertainty(value("5", "um", &[], &[])),
        outcome.to_owned(),
        cell(value("7", "mm", &[], &["L1"])),
        r#"{"kind":"missing","text":"no result"}"#.to_owned(),
    ];
    let expected = [
        "1,250 mm",
        "0.5 (rounds to the limit; two) [a]",
        "3 um [b]",
        "4 um [b]",
        "5 um [c]",
        "does not conform [d]",
        "7 mm [a]",
        "no result",
    ];
    let notes = ["[a] L1", "[b] L1; UEC-1", "[c] UEC-1", "[d] L1; dr:x@1"];
    // In a text, with a line end after each.
    let end = r#"{"kind":"literal","text":"\n"}"#;
    let payload = format!(r#"{{"schema":"resolved_text@1","runs":[{},{end}]}}"#, runs.join(&format!(",{end},")));
    let in_text = shown(&lay(&report(&[&[block("b", "text", &payload)]])).pages[0]);
    assert_eq!(in_text, [&expected[..], &notes].concat());
    // In the rows of a table.
    let rows: Vec<String> = runs.iter().map(|r| format!("[{r}]")).collect();
    let payload = format!(r#"{{"schema":"resolved_table@1","header":["V"],"rows":[{}]}}"#, rows.join(","));
    let in_table = shown(&lay(&report(&[&[block("b", "table", &payload)]])).pages[0]);
    assert_eq!(in_table, [&["V"], &expected[..], &notes].concat());
}

/// After `[z]` comes `[aa]`. Notes that would fill the pages come once, after the table.
#[test]
fn many_notes_come_after_the_table() {
    let cell = |i: i32| format!(r#"[{{"kind":"value","value":{}}}]"#, value("1", "mm", &[], &[&format!("L{i}")]));
    let payload = |n| {
        let rows: Vec<String> = (0..n).map(cell).collect();
        format!(r#"{{"schema":"resolved_table@1","header":["V"],"rows":[{}]}}"#, rows.join(","))
    };
    let layout = lay(&report(&[&[block("b", "table", &payload(730))]]));
    let texts: Vec<String> = layout.pages.iter().flat_map(shown).collect();
    let notes: Vec<&String> = texts.iter().filter(|t| t.starts_with('[')).collect();
    assert_eq!(notes.len(), 730);
    for (i, note) in [(0, "[a] L0"), (25, "[z] L25"), (26, "[aa] L26"), (701, "[zz] L701"), (702, "[aaa] L702")] {
        assert_eq!(notes[i], note);
    }
    assert!(texts[texts.len() - 730..].iter().all(|t| t.starts_with('[')));
    // So do those that take more than a quarter of the page.
    for (n, times) in [(20, 2), (21, 1)] {
        let rows: Vec<String> = (0..100).map(|i| cell(i % n)).collect();
        let payload = format!(r#"{{"schema":"resolved_table@1","header":["V"],"rows":[{}]}}"#, rows.join(","));
        let layout = lay(&report(&[&[block("b", "table", &payload)]]));
        assert!(layout.pages.len() >= 2);
        let count = layout.pages.iter().flat_map(shown).filter(|t| t == "[a] L0").count();
        assert_eq!(count, if times == 1 { 1 } else { layout.pages.len() }, "{n}");
    }
    // A few are on every page. What comes after the table has the whole page again.
    let rows: Vec<String> = (0..200).map(|i| cell(i % 3)).collect();
    let payload = format!(r#"{{"schema":"resolved_table@1","header":["V"],"rows":[{}]}}"#, rows.join(","));
    let layout = lay(&report(&[&[block("b", "table", &payload), words("w", &"after\\n".repeat(150))]]));
    let of_table = layout.pages.iter().filter(|p| p.boxes[0].block == "b");
    assert_eq!(of_table.clone().count(), 4);
    for page in of_table {
        assert_eq!(shown(page).iter().filter(|t| t.starts_with('[')).count(), 3);
    }
    let full = layout.pages[4].boxes[0].rect;
    assert!(full.y == 20_000 && full.y + full.height > 277_000 - 4_800, "{full:?}");
}

/// Two characteristics of one name are told apart by their IDs, and a stage without a result says so.
#[test]
fn rows_and_stages_can_be_told_apart() {
    let row = |name: &str, id: &str, cells: &str| {
        format!(r#"{{"name":"{name}","characteristic_id":"{id}","nominal":null,"cells":[{cells}]}}"#)
    };
    let stages = |rows: &[String]| {
        format!(r#"{{"schema":"resolved_table@1","stages":["s1","s2"],"rows":[{}]}}"#, rows.join(","))
    };
    let none = |id: &str| format!(r#"{{"stage_id":"{id}","status":"no result"}}"#);
    let both = format!("{},{}", none("s1"), none("s2"));
    let rows = [row("A", "id-1", &both), row("B", "id-2", &both), row("A", "id-3", &both)];
    let texts = shown(&lay(&report(&[&[block("t", "table", &stages(&rows))]])).pages[0]);
    for (text, times) in [("id-1", 1), ("id-2", 0), ("id-3", 1), ("no result", 6), ("Stage 2", 1), ("s2", 1)] {
        assert_eq!(texts.iter().filter(|t| *t == text).count(), times, "{text}");
    }
    let reason = |cells: String| match laid(
        &report(&[&[block("t", "table", &stages(&[row("A", "i", &cells)]))]]),
        &Setup::default(),
    ) {
        Err(LayoutError::UnsupportedBlock { reason, .. }) => reason,
        other => panic!("{other:?}"),
    };
    assert_eq!(reason(format!("{},{}", none("s2"), none("s1"))), "a cell of another stage than its column");
    assert_eq!(reason(none("s1")), "a row with another number of stages");
    let hidden = both.replacen(r#""status""#, r#""decision":{"text":"does not conform"},"status""#, 1);
    assert_eq!(reason(hidden), "a stage with a status and a result");
}

/// What cannot be shown is refused, with the block that is to blame.
#[test]
fn refusals_name_the_block() {
    let code = |report: &str, setup: &Setup| {
        let e = laid(report, setup).unwrap_err();
        assert!(e.to_string().starts_with(e.code()), "{e}");
        e.to_string()
    };
    let default = Setup::default();
    let of = |b: String| code(&report(&[&[words("ok", "x"), b]]), &default);
    assert_eq!(of(block("c", "chart", "{}")), "report.unsupported_block{c}: no layout for this kind");
    let number = r#"{"schema":"resolved_text@1","runs":[{"kind":"page_placeholder","field":"page_number"}]}"#;
    assert_eq!(
        of(block("n", "text", number)),
        "report.unsupported_block{n}: a page number outside of a header or footer"
    );
    let in_frame = framed("h", [0, 0, 1_000, 1_000], "x").replace(r#""kind":"text""#, r#""kind":"header""#);
    assert!(of(in_frame).starts_with("report.unsupported_block{h}: a header or footer in a frame"));
    assert!(of(table("t", &["A", "B"], &[vec!["1".into()]])).starts_with("report.unsupported_block{t}: a row with"));
    let tall = table("t", &[&"a ".repeat(40_000)], &[]);
    assert_eq!(of(tall), "report.unsupported_block{t}: a header higher than the page");
    // Below that there is room for at least one line of each row.
    for lines in 60..80 {
        let titles = vec!["a"; lines].join("\\n");
        match laid(&report(&[&[table("t", &[&titles], &[vec!["x\\nx".into()]])]]), &default) {
            Ok(layout) => assert_eq!(layout.pages.iter().flat_map(shown).filter(|t| t == "x").count(), 2),
            Err(e) => assert!(lines > 65 && matches!(e, LayoutError::UnsupportedBlock { .. }), "{lines} {e}"),
        }
    }
    for frame in [[0, 0, 0, 100], [0, 0, 100, 200_001], [-200_001, 0, 100, 100]] {
        assert!(of(framed("f", frame, "x")).starts_with("report.resolved_invalid{a frame"), "{frame:?}");
    }

    assert_eq!(code(&report(&[]), &default), "report.resolved_invalid{no pages}");
    assert_eq!(code(&report(&[&[]]).replace("report@1", "report@2"), &default), "report.resolved_invalid{schema}");
    let page = |change: fn(&mut PageSetup)| {
        let mut setup = Setup::default();
        change(&mut setup.default);
        code(&report(&[&[]]), &setup)
    };
    assert_eq!(page(|p| p.left = 17_001), "report.layout_invalid{body_width, less than 20 mm}");
    assert_eq!(page(|p| p.header = 23_701), "report.layout_invalid{body_height, less than 20 mm}");
    assert!(page(|p| p.top = -1).starts_with("report.layout_invalid{page, "));
    assert_eq!(laid(&report(&[&[]]), &default).unwrap().pages.len(), 1);

    let empty: Vec<&[String]> = vec![&[]; MAX_PAGES];
    assert_eq!(laid(&report(&empty), &default).unwrap().pages.len(), MAX_PAGES);
    assert_eq!(code(&report(&[&empty[..], &[&[]]].concat()), &default), "report.too_many_pages{5000}");
    let lines = words("w", &"x\\n".repeat(53 * MAX_PAGES));
    assert_eq!(code(&report(&[&[lines]]), &default), "report.too_many_pages{5000}");
}

/// A character that no font has gives one warning, however often it is there.
#[test]
fn a_missing_character_is_reported_once() {
    let layout = lay(&report(&[&[words("a", "\u{4e2d} \u{4e2d}"), words("b", "\u{4e2d}")]]));
    let codes: Vec<_> = layout.warnings.iter().map(|w| format!("{} {w:?}", w.code())).collect();
    assert_eq!(codes, ["report.glyph_missing GlyphMissing { code_point: 20013 }"]);
}
