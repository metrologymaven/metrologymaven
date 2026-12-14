//! Acceptance criteria of spec node RPT.BALLOON.AUTO.PARSE. What each text means is written down by
//! hand in `fixtures/rpt/balloon/auto/make_corpus.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_report::balloon::auto_parse::{self, Confidence, Drawn, ParsedCallout, ParsedSheet, Reason, Requirement, Unit};
use fid_report::balloon::auto_text::{
    extract_pdf_page, DrawingTextMap, ExtractedPage, PageKind, SheetRect, SheetSegment, TextRun,
};
use fid_report::balloon::sheet::SheetId;
use fid_report::doc::text::Untrusted;
use fid_report::doc::ReportError;

type Map = BTreeMap<String, CValue>;
type Words = BTreeMap<u32, Vec<SheetRect>>;
/// Where the text with a number is, and what is drawn with lines around it.
type Crowd<'a> = (fn(i64) -> (i64, i64), &'a dyn Fn(i64) -> SheetSegment);

fn obj(v: &CValue) -> &Map {
    match v {
        CValue::Obj(m) => m,
        _ => panic!("not an object: {v:?}"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        _ => panic!("not a list: {v:?}"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        _ => panic!("not a string: {v:?}"),
    }
}

fn corpus() -> Map {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon/auto/callouts_corpus.json");
    obj(&parse(&std::fs::read(path).unwrap()).unwrap()).clone()
}

fn sheet(runs: Vec<TextRun>, frame_boxes: Vec<SheetRect>) -> DrawingTextMap {
    let sheet = SheetId::parse("01930000-0000-7000-8000-000000000001").unwrap();
    DrawingTextMap { sheet, page_kind: PageKind::Vector, runs, frame_boxes, warnings: Vec::new() }
}

/// Parses a sheet on which the boxes are drawn with their four sides.
fn parse_sheet(map: &DrawingTextMap, given: Option<Unit>) -> Result<ParsedSheet, ReportError> {
    let sides = |b: &SheetRect| {
        let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)];
        (0..4).map(move |i| {
            let ((x0, y0), (x1, y1)) = (corners[i], corners[(i + 1) % 4]);
            SheetSegment { x0, y0, x1, y1 }
        })
    };
    let segments: Vec<SheetSegment> = map.frame_boxes.iter().flat_map(sides).collect();
    auto_parse::parse_sheet(map, Drawn { segments: &segments, words: &BTreeMap::new(), complete: true }, given)
}

fn run(id: usize, text: &str, bbox: SheetRect, font_h_cmm: i64, angle_mdeg: i32) -> TextRun {
    TextRun { id: u32::try_from(id).unwrap(), text: Untrusted::text(text).unwrap(), bbox, font_h_cmm, angle_mdeg }
}

fn map_of(case: &Map) -> DrawingTextMap {
    let runs = arr(&case["runs"]).iter().enumerate().map(|(i, r)| {
        let r = obj(r);
        let bbox = SheetRect::from_value(&r["bbox"]).unwrap();
        let num = |k: &str| st(&r[k]).parse::<i64>().unwrap();
        run(i + 1, st(&r["text"]), bbox, num("font_h_cmm"), i32::try_from(num("angle_mdeg")).unwrap())
    });
    sheet(runs.collect(), arr(&case["boxes"]).iter().map(|b| SheetRect::from_value(b).unwrap()).collect())
}

fn given(case: &Map) -> Option<Unit> {
    let CValue::Str(u) = &case["given_unit"] else { return None };
    Unit::ALL.iter().copied().find(|x| x.as_str() == u)
}

/// AC-1 to AC-4: every case of the corpus gives exactly what is written down for it.
#[test]
fn the_corpus_reads_as_written() {
    let corpus = corpus();
    let mut wrong = Vec::new();
    for case in arr(&corpus["cases"]).iter().map(obj) {
        let got = parse_sheet(&map_of(case), given(case)).unwrap().to_value();
        if got != case["expected"] {
            let show = |v: &CValue| String::from_utf8(to_canonical_bytes(v).unwrap()).unwrap();
            wrong.push(format!("{}\n  want {}\n  got  {}", st(&case["name"]), show(&case["expected"]), show(&got)));
        }
    }
    assert!(wrong.is_empty(), "{} wrong\n{}", wrong.len(), wrong.join("\n"));
    let count = |k: &str| st(&obj(&corpus["counts"])[k]).parse::<usize>().unwrap();
    assert!(count("single") >= 100 && count("unclear") >= 15 && count("notes") >= 50);
}

/// AC-6: the sample drawing, from the PDF to the callouts.
#[test]
fn the_bracket_drawing() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon/auto/vector_bracket.pdf");
    let sheet = SheetId::parse("01930000-0000-7000-8000-000000000001").unwrap();
    let page = extract_pdf_page(sheet, &std::fs::read(path).unwrap(), 0, true).unwrap();
    let got = parse_sheet(&page.map, Some(Unit::Mm)).unwrap();
    let show = |c: &ParsedCallout| {
        let opt = |t: &Option<String>| t.clone().unwrap_or_else(|| "-".into());
        let what = match &c.requirement {
            Requirement::Dimension(d) => {
                let (n, u, l) = (opt(&d.nominal), opt(&d.upper), opt(&d.lower));
                format!("{} {n} {u} {l} {}", d.form.as_str(), opt(&d.fit))
            }
            Requirement::Frame(f) => {
                let datums: Vec<&str> = f.datums.iter().map(|d| d.label.as_str()).collect();
                format!("{} {} {}", f.symbol.as_str(), opt(&f.tolerance), datums.join(" "))
            }
            Requirement::Other(o) => o.as_str().to_string(),
        };
        (what.trim_end().to_string(), c.count, c.confidence)
    };
    use Confidence::{High, Medium};
    let want = [
        ("linear 120.0 +0.1 -0.1 -", 1, High),
        ("linear 60.00 +0.05 -0.05 -", 1, High),
        ("diameter 12.00 +0.05 -0.05 -", 1, High),
        ("diameter 6.50 - - H7", 2, High),
        ("linear 45.00 +0.02 -0.01 -", 1, High),
        ("linear 30.00 - - -", 1, Medium),
        ("linear 18.50 +0.05 -0.05 -", 1, High),
        ("linear 8.00 +0.02 -0.02 -", 1, High),
        ("radius 4.0 - - -", 1, Medium),
        ("thread", 1, Medium),
        ("chamfer 2 - - -", 1, Medium),
        ("surface_texture", 1, Medium),
        ("Position 0.05 A B C", 1, Medium),
        ("Perpendicularity 0.02 A", 1, High),
        ("Flatness 0.01", 1, High),
    ];
    let got: Vec<_> = got.callouts.iter().map(show).collect();
    assert_eq!(got, want.map(|(t, n, c)| (t.to_string(), n, c)));
}

/// The same sheet, read from another side: turned by quarter turns counter-clockwise.
fn turned(page: &ExtractedPage, turns: i32) -> (DrawingTextMap, Vec<SheetSegment>, Words) {
    let at = |x: i64, y: i64| match turns {
        0 => (x, y),
        1 => (y, -x),
        2 => (-x, -y),
        _ => (-y, x),
    };
    let area = |r: SheetRect| {
        let ((ax, ay), (bx, by)) = (at(r.x0, r.y0), at(r.x1, r.y1));
        SheetRect::new(ax.min(bx), ay.min(by), ax.max(bx), ay.max(by))
    };
    let mut map = page.map.clone();
    map.frame_boxes.iter_mut().for_each(|b| *b = area(*b));
    map.runs.iter_mut().for_each(|r| (r.bbox, r.angle_mdeg) = (area(r.bbox), turns * 90_000));
    let line = |s: &SheetSegment| {
        let ((x0, y0), (x1, y1)) = (at(s.x0, s.y0), at(s.x1, s.y1));
        SheetSegment { x0, y0, x1, y1 }
    };
    let words = page.words.iter().map(|(id, w)| (*id, w.iter().map(|w| area(*w)).collect()));
    (map, page.segments.iter().map(line).collect(), words.collect())
}

/// With more than 2,048 lines at a frame it is not certain, whatever they are.
#[test]
fn a_frame_under_too_many_lines_is_not_certain() {
    let at = |x: i64| SheetRect::new(x, 5000, x + 300, 5350);
    let map = sheet(vec![run(1, "⏥", at(5100), 350, 0), run(2, "0.1", at(5800), 350, 0)], Vec::new());
    let line = |x0: i64, y0: i64, x1: i64, y1: i64| SheetSegment { x0, y0, x1, y1 };
    let walls = [5000, 5600, 6300].map(|x| line(x, 4800, x, 5500));
    let edges = [4800, 5500].map(|y| line(5000, y, 6300, y));
    for (n, want) in [(5, Confidence::High), (2048, Confidence::High), (2049, Confidence::Low)] {
        // The first side again and again.
        let mut segments = [walls.as_slice(), &edges].concat();
        segments.resize(n, walls[0]);
        let drawn = Drawn { segments: &segments, words: &BTreeMap::new(), complete: true };
        let got = auto_parse::parse_sheet(&map, drawn, Some(Unit::Mm)).unwrap().callouts;
        assert_eq!((got.len(), got[0].confidence), (1, want), "{n}");
    }
}

/// What is drawn on a word is the word, and what is drawn between two words is something else. If the places of
/// the words are not known, as in a text from a vision program, anything drawn in the row makes it uncertain.
#[test]
fn the_space_between_words_is_not_text() {
    let map = sheet(vec![run(1, "⏥ 0.1", SheetRect::new(5100, 5000, 6600, 5350), 350, 0)], Vec::new());
    let words =
        BTreeMap::from([(1, vec![SheetRect::new(5100, 5000, 5400, 5350), SheetRect::new(6000, 5000, 6600, 5350)])]);
    let unknown = BTreeMap::new();
    let line = |x0: i64, y0: i64, x1: i64, y1: i64| SheetSegment { x0, y0, x1, y1 };
    let frame = [line(5000, 4800, 6800, 4800), line(5000, 5500, 6800, 5500)].into_iter();
    let frame: Vec<SheetSegment> = frame.chain([5000, 5550, 6800].map(|x| line(x, 4800, x, 5500))).collect();
    for (x, words, want) in [
        (None, &words, Confidence::High),
        (None, &unknown, Confidence::High),
        (Some(6200), &words, Confidence::High),
        (Some(6200), &unknown, Confidence::Low),
        (Some(5700), &words, Confidence::Low),
        (Some(5700), &unknown, Confidence::Low),
    ] {
        let mut segments = frame.clone();
        segments.extend(x.map(|x| line(x, 5100, x + 100, 5250)));
        let got = auto_parse::parse_sheet(&map, Drawn { segments: &segments, words, complete: true }, Some(Unit::Mm));
        let got = got.unwrap().callouts;
        assert_eq!((got.len(), got[0].confidence), (1, want), "{x:?}");
    }
}

/// `drawn_frames.pdf` has a frame on each sheet, and the generator says which texts have all that is drawn. A
/// frame with a letter that is not in the text, or with a sign drawn as lines, is `low` in every size and
/// style of drawing; lines that do not belong to the frame change nothing.
#[test]
fn a_frame_is_read_as_it_is_drawn() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon/auto");
    let pdf = std::fs::read(dir.join("drawn_frames.pdf")).unwrap();
    let names = parse(&std::fs::read(dir.join("drawn_frames.json")).unwrap()).unwrap();
    let id = SheetId::parse("01930000-0000-7000-8000-000000000001").unwrap();
    let (mut wrong, mut clear) = (Vec::new(), 0);
    for (i, case) in arr(&obj(&names)["sheets"]).iter().map(obj).enumerate() {
        let page = extract_pdf_page(id, &pdf, u32::try_from(i).unwrap(), true).unwrap();
        let read = |complete, turns| {
            let (map, segments, words) = turned(&page, turns);
            let drawn = Drawn { segments: &segments, words: &words, complete };
            let got = auto_parse::parse_sheet(&map, drawn, Some(Unit::Mm)).unwrap().callouts;
            let frames = got.into_iter().filter(|c| matches!(c.requirement, Requirement::Frame(_)));
            frames.collect::<Vec<_>>()
        };
        let want = case["clear"] == CValue::Bool(true);
        let frames = read(!page.segments_cut, 0);
        let is_low = |c: &&ParsedCallout| c.confidence == Confidence::Low;
        if frames.is_empty() || want == frames.iter().any(|c| is_low(&c)) {
            wrong.push(format!("{}: {:?}", st(&case["name"]), frames));
        }
        // The lower one of two rows is whole in each case.
        if frames.len() == 2 {
            assert!(!is_low(&&frames[1]), "{}", st(&case["name"]));
        }
        // If some lines of the sheet are not known, no frame is certain.
        assert!(read(false, 0).iter().all(|c| is_low(&c)));
        // From each side the same is read.
        let said = |frames: &[ParsedCallout]| {
            let one = |c: &ParsedCallout| (c.raw_text.clone(), c.requirement.clone(), c.reasons.clone());
            let mut all: Vec<_> = frames.iter().map(one).map(|c| format!("{c:?}")).collect();
            all.sort_unstable();
            all
        };
        for turns in 1..4 {
            assert_eq!(said(&read(true, turns)), said(&frames), "{} turned {turns}", st(&case["name"]));
        }
        clear += usize::from(want);
    }
    assert!(wrong.is_empty(), "{} wrong\n{}", wrong.len(), wrong.join("\n"));
    assert_eq!(clear, 70);
}

/// A compartment whose letter is not in the text makes the frame `low`, however the frame is drawn. The last
/// case of each drawing is the frame with nothing missing. If only the lines between the compartments are
/// drawn as such, the texts are too far apart to be joined, and in a box without them nothing shows where the
/// compartments end. Both are always `low`.
#[test]
fn a_compartment_without_a_text_is_noticed() {
    // Compartments of 7 mm, the second one 14 mm wide.
    let walls = [1000, 1700, 3100, 3800, 4500, 5200];
    let texts = ["⌖", "Ø0.05", "A", "B", "C"];
    let cell = |i: usize| SheetRect::new(walls[i], 2000, walls[i + 1], 2700);
    let cells: Vec<SheetRect> = (0..5).map(cell).collect();
    let wall = |x: i64| SheetRect::new(x, 2000, x, 2700);
    let whole = SheetRect::new(1000, 2000, 5200, 2700);
    let with_lines: Vec<SheetRect> = [whole].into_iter().chain(walls[1..5].iter().map(|x| wall(*x))).collect();
    let lines: Vec<SheetRect> = walls.iter().map(|x| wall(*x)).collect();
    let with_whole: Vec<SheetRect> = cells.iter().copied().chain([whole]).collect();
    let drawings = [("cells", cells), ("cells and frame", with_whole), ("frame and lines", with_lines)];
    let drawings = drawings.into_iter().chain([("lines", lines), ("frame", vec![whole])]);
    for (name, boxes) in drawings {
        for missing in [Some(2), Some(3), Some(4), None] {
            let shown = (0..5).filter(|i| Some(*i) != missing).map(|i| {
                let width = 210 * i64::try_from(texts[i].chars().count()).unwrap();
                let x = (walls[i] + walls[i + 1] - width) / 2;
                run(i + 1, texts[i], SheetRect::new(x, 2175, x + width, 2525), 350, 0)
            });
            let got = parse_sheet(&sheet(shown.collect(), boxes.clone()), Some(Unit::Mm)).unwrap();
            let frame = got.callouts.iter().find(|c| matches!(c.requirement, Requirement::Frame(_))).unwrap();
            let is_low = frame.confidence == Confidence::Low;
            assert_eq!(
                is_low,
                missing.is_some() || ["lines", "frame"].contains(&name),
                "{name}, {missing:?}: {frame:?}"
            );
        }
    }
}

/// A letter in a circle that is drawn is a modifier, and the text does not say so. Such a frame is never read
/// as one with another datum.
#[test]
fn a_letter_in_a_drawn_circle_is_not_a_datum() {
    let walls = [1000, 1700, 3600, 4300, 5000, 5700];
    let cell = |i: usize| SheetRect::new(walls[i], 2000, walls[i + 1], 2700);
    let cells: Vec<SheetRect> = (0..5).map(cell).collect();
    let mut with_lines: Vec<SheetRect> = walls.iter().map(|x| SheetRect::new(*x, 2000, *x, 2700)).collect();
    with_lines.push(SheetRect::new(1000, 2000, 5700, 2700));
    let letters = [("M", 2950), ("F", 2950), ("M", 4750), ("L", 5450), ("", 0)];
    // Without a frame the datums are too far off to belong to it, so only the first two are in question.
    for (name, frame, n) in [("cells", cells, 5), ("frame and lines", with_lines, 5), ("no frame", Vec::new(), 2)] {
        for (letter, x) in letters.into_iter().take(n) {
            let width = |t: &str| 210 * i64::try_from(t.chars().count()).unwrap();
            let mut texts = vec![("⌖", 1245), ("Ø0.05", 1750), ("A", 3700), ("B", 4400), ("C", 5200)];
            let mut boxes = frame.clone();
            if !letter.is_empty() {
                texts.push((letter, x));
                boxes.push(SheetRect::new(x - 60, 2140, x + 270, 2560));
            }
            let runs = texts.iter().enumerate();
            let runs = runs.map(|(i, (t, x))| run(i + 1, t, SheetRect::new(*x, 2175, x + width(t), 2525), 350, 0));
            let got = parse_sheet(&sheet(runs.collect(), boxes), Some(Unit::Mm)).unwrap();
            let frame = got.callouts.iter().find(|c| matches!(c.requirement, Requirement::Frame(_))).unwrap();
            let is_low = frame.confidence == Confidence::Low;
            assert_eq!(is_low, !letter.is_empty(), "{name}, {letter} at {x}: {frame:?}");
        }
    }
}

/// The texts of every case, each once.
fn texts() -> Vec<String> {
    let corpus = corpus();
    let all =
        arr(&corpus["cases"]).iter().flat_map(|c| arr(&obj(c)["runs"]).iter().map(|r| st(&obj(r)["text"]).to_owned()));
    all.collect::<BTreeSet<_>>().into_iter().collect()
}

fn one(text: &str) -> ParsedSheet {
    let map = sheet(vec![run(1, text, SheetRect::new(0, 0, 2000, 350), 350, 0)], Vec::new());
    parse_sheet(&map, Some(Unit::Mm)).unwrap()
}

/// Every number of the result stands in the text, with nothing before or after it that could belong
/// to it (REQ-003, AC-3).
fn assert_numbers_are_in_the_text(parsed: &ParsedSheet) {
    for c in &parsed.callouts {
        let raw = c.raw_text.untrusted_value().as_str().replace(',', ".");
        // Runs that touch are one word, but the raw text has a space between any two runs.
        let touching = if c.run_ids.len() > 1 { raw.replace(' ', "") } else { String::new() };
        let all = raw.split(|c: char| !c.is_ascii_digit() && c != '.');
        let written: BTreeSet<&str> = all.chain(touching.split(|c: char| !c.is_ascii_digit() && c != '.')).collect();
        let check = |n: &Option<String>| {
            let Some(n) = n else { return };
            let n = n.trim_start_matches(['+', '-']);
            let bare = n.strip_prefix('0').unwrap_or(n);
            assert!(written.contains(n) || written.contains(bare), "{n} is not in {raw}");
        };
        match &c.requirement {
            Requirement::Dimension(d) => {
                [&d.nominal, &d.upper, &d.lower].into_iter().for_each(check);
                let fit = d.fit.iter().flat_map(|f| f.split('/'));
                fit.for_each(|f| assert!(raw.contains(f), "{f} is not in {raw}"));
            }
            Requirement::Frame(f) => {
                check(&f.tolerance);
                for label in f.datums.iter().flat_map(|d| d.label.split('-')) {
                    assert!(raw.contains(label), "{label} is not in {raw}");
                }
            }
            Requirement::Other(_) => {}
        }
        let count = c.count.to_string();
        let from_above = c.reasons.contains(&Reason::CountFromAbove);
        assert!(c.count == 1 || from_above || written.contains(count.as_str()), "{count} is not in {raw}");
        assert_eq!(c.confidence, c.reasons.iter().map(|r| r.confidence()).min().unwrap_or(Confidence::High));
        assert!(c.reasons.windows(2).all(|w| w[0] < w[1]));
    }
}

/// Damaged texts: each character of each text left out, doubled, or replaced by one of a few others.
/// Nothing panics and no number is made up.
#[test]
fn damaged_texts_give_no_new_numbers() {
    let mut seen = 0;
    for text in texts() {
        assert_numbers_are_in_the_text(&one(&text));
        let chars: Vec<char> = text.chars().collect();
        for i in 0..chars.len() {
            for with in
                ["", "#", "?", " ", ".", "0", "-", "+", "±", "X", "Ø", "|", "(", "]", "Ⓜ", "\u{202e}", "\u{301}"]
            {
                let cut: String =
                    chars[..i].iter().chain(with.chars().collect::<Vec<_>>().iter()).chain(&chars[i + 1..]).collect();
                assert_numbers_are_in_the_text(&one(&cut));
                let doubled: String =
                    chars[..i].iter().chain(with.chars().collect::<Vec<_>>().iter()).chain(&chars[i..]).collect();
                assert_numbers_are_in_the_text(&one(&doubled));
                seen += 2;
            }
        }
    }
    assert!(seen > 20_000, "{seen}");
}

/// What a person sees as damaged is never `high`.
#[test]
fn something_over_a_number_is_never_high() {
    for text in texts() {
        for (i, c) in text.char_indices().filter(|(_, c)| c.is_ascii_digit()) {
            let mut hidden = text.clone();
            hidden.replace_range(i..i + c.len_utf8(), "#");
            // `Ø6.6 THRU ⌴ Ø11 ↧ #.8`: the first two stand. The last one names what is wrong.
            if let Some(c) = one(&hidden).callouts.last() {
                let other = matches!(c.requirement, Requirement::Other(_));
                assert!(other || c.confidence == Confidence::Low, "{hidden}: {c:?}");
            }
        }
    }
}

fn ids(parsed: &ParsedSheet) -> Vec<u32> {
    // Callouts of one line have the same runs.
    let mut lines: BTreeSet<Vec<u32>> = parsed.callouts.iter().map(|c| c.run_ids.clone()).collect();
    lines.extend(parsed.notes.iter().map(|n| n.run_ids.clone()));
    let mut all: Vec<u32> = lines.into_iter().flatten().collect();
    all.sort_unstable();
    all
}

/// A simple repeatable source of numbers (xorshift).
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

/// Every run is in exactly one line, however the texts and boxes lie, and the order of the boxes
/// does not matter (REQ-002, REQ-005).
#[test]
fn no_run_is_lost_or_used_twice() {
    let texts = texts();
    let mut rng = Rng(7);
    for round in 0..400 {
        let size = [400, 3000, 12_000][round % 3];
        let n = rng.below(40);
        let mut runs = Vec::new();
        for i in 0..n {
            let text = &texts[rng.below(texts.len())];
            let h = [0, 120, 250, 350, 360, 700][rng.below(6)];
            let [x, y, w] = [size, size, 4000].map(|m| i64::try_from(rng.below(m)).unwrap());
            let turn = [0, 0, 0, 90_000, 180_000, 270_000, 359_500, -90_000, 33_000, i32::MAX, i32::MIN][rng.below(11)];
            let bbox = if turn == 0 { SheetRect::new(x, y, x + w, y + h) } else { SheetRect::new(x, y, x + h, y + w) };
            runs.push(run(i + 1, text, bbox, h, turn));
        }
        let mut boxes: Vec<SheetRect> = (0..rng.below(30))
            .map(|_| {
                let [x, y, w, h] = [size, size, 5000, 900].map(|m| i64::try_from(rng.below(m)).unwrap());
                SheetRect::new(x, y, x + w, y + h)
            })
            .collect();
        let parsed = parse_sheet(&sheet(runs.clone(), boxes.clone()), None).unwrap();
        assert_eq!(ids(&parsed), (1..=u32::try_from(n).unwrap()).collect::<Vec<_>>(), "round {round}");
        assert_numbers_are_in_the_text(&parsed);
        boxes.reverse();
        assert_eq!(parse_sheet(&sheet(runs, boxes), None).unwrap(), parsed);
    }
}

/// Coordinates far outside of a sheet and very long texts.
#[test]
fn extreme_input_is_handled() {
    let corners = [i64::MIN, -1, 0, 1, i64::MAX];
    let mut runs = Vec::new();
    for x in corners {
        for y in corners {
            for h in [i64::MIN, 0, i64::MAX] {
                let id = runs.len() + 1;
                runs.push(run(id, "Ø12.00 ±0.05", SheetRect { x0: x, y0: y, x1: y, y1: x }, h, 0));
            }
        }
    }
    let boxes = corners.iter().map(|c| SheetRect { x0: *c, y0: i64::MIN, x1: i64::MAX, y1: *c }).collect();
    let n = u32::try_from(runs.len()).unwrap();
    assert_eq!(ids(&parse_sheet(&sheet(runs, boxes), None).unwrap()), (1..=n).collect::<Vec<_>>());

    // Runs that touch would give a text longer than a text may be. They are not joined then.
    let long = "9".repeat(4000);
    let runs =
        (0..3).map(|i| run(i + 1, &long, SheetRect::new(2000 * i as i64, 0, 2000 * (i as i64 + 1), 350), 350, 0));
    let parsed = parse_sheet(&sheet(runs.collect(), Vec::new()), None).unwrap();
    assert_eq!((parsed.notes.len(), ids(&parsed)), (3, vec![1, 2, 3]));
}

/// Each requirement has a copy of the text, so a line gives only some of them.
#[test]
fn a_line_has_a_largest_number_of_requirements() {
    let text = format!("1.0 DP{}", " 1DP".repeat(1000));
    let map = sheet(vec![run(1, &text, SheetRect::new(0, 0, 9000, 350), 350, 0)], Vec::new());
    let got = parse_sheet(&map, Some(Unit::Mm)).unwrap();
    assert_eq!(got.callouts.len(), 12);
    let (last, others) = got.callouts.split_last().unwrap();
    assert!(last.reasons.contains(&Reason::UnparsedText));
    assert!(others.iter().all(|c| !c.reasons.contains(&Reason::UnparsedText)));
}

/// The neighbour is found also when many other texts begin before it.
#[test]
fn a_neighbour_among_many_texts() {
    let many = |n: usize| {
        let mut runs: Vec<_> = (0..n)
            .map(|i| run(i + 1, "x", SheetRect::new(5000 + i as i64, 5100, 5050 + i as i64, 5160), 60, 0))
            .collect();
        runs.push(run(n + 1, "12.00", SheetRect::new(5000, 5000, 6050, 5350), 350, 0));
        runs.push(run(n + 2, "±0.1", SheetRect::new(6200, 5000, 7000, 5350), 350, 0));
        parse_sheet(&sheet(runs, Vec::new()), Some(Unit::Mm)).unwrap().callouts.remove(0)
    };
    let dimension = |c: &ParsedCallout| matches!(&c.requirement, Requirement::Dimension(d) if d.upper.is_some());
    assert!(dimension(&many(0)) && dimension(&many(100)));
}

/// The tokens of a text are found in one pass over it.
#[test]
fn a_text_of_percent_signs_takes_no_time() {
    let runs = (1..=20).map(|i| {
        let at = 1000 * i as i64;
        run(i, &"%".repeat(4096), SheetRect::new(0, at, 9000, at + 350), 350, 0)
    });
    let start = std::time::Instant::now();
    let got = parse_sheet(&sheet(runs.collect(), Vec::new()), Some(Unit::Mm)).unwrap();
    assert_eq!(got.notes.len(), 20);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

/// The largest sheet that the text extraction gives is read in a time that does not grow with the
/// square of the runs, also when everything lies in one place or in one column.
#[test]
fn a_full_sheet_takes_seconds_at_most() {
    const N: usize = 50_000;
    let places: [fn(i64) -> (i64, i64); 4] =
        [|i| ((i % 250) * 400, (i / 250) * 400), |_| (0, 0), |i| (0, i * 360), |i| (i * 300, 0)];
    for (place, text) in places.into_iter().zip(["4X", "+0.1", "⌴ Ø5.0", "12.01"]) {
        let at = |i: usize| {
            let (x, y) = place(i as i64);
            SheetRect::new(x, y, x + 300, y + 350)
        };
        let map = sheet((0..N).map(|i| run(i + 1, text, at(i), 350, 0)).collect(), (0..N).map(at).collect());
        let began = std::time::Instant::now();
        assert_eq!(ids(&parse_sheet(&map, None).unwrap()).len(), N);
        let took = began.elapsed();
        assert!(took.as_secs() < 60, "{text} {took:?}");
        println!("{text} {took:?}");
    }
    // As many lines as the extraction gives, with frames between them: a mesh over the sheet, frames on each
    // other, and lines that all go past each frame.
    let mesh =
        |i: i64| SheetSegment { x0: i % 500 * 100, y0: i / 500 * 200, x1: i % 500 * 100 + 90, y1: i / 500 * 200 };
    let pile = |i: i64| SheetSegment { x0: i % 2000, y0: -100, x1: i % 2000, y1: 450 };
    let long = |i: i64| SheetSegment { x0: i, y0: 0, x1: i, y1: 1_000_000 };
    let kinds: [Crowd<'_>; 3] = [(places[0], &mesh), (places[1], &pile), (places[2], &long)];
    for (n, (place, line)) in kinds.into_iter().enumerate() {
        let at = |i: usize| {
            let (x, y) = place(i as i64);
            SheetRect::new(x, y, x + 300, y + 350)
        };
        let map = sheet((0..N).map(|i| run(i + 1, "⌖|0.1|A", at(i), 350, 0)).collect(), Vec::new());
        let segments: Vec<SheetSegment> = (0..300_000).map(line).collect();
        let began = std::time::Instant::now();
        let got =
            auto_parse::parse_sheet(&map, Drawn { segments: &segments, words: &BTreeMap::new(), complete: true }, None)
                .unwrap();
        assert_eq!(ids(&got).len(), N);
        let took = began.elapsed();
        assert!(took.as_secs() < 60, "lines {n} {took:?}");
        println!("lines {n} {took:?}");
    }
}
