//! `RPT.BALLOON.AUTO.TEXT`: characters and widths of the fonts in a PDF, form XObjects and filters
//! (AC-6 to AC-8). The files of `producers/` were written by other programs; `seen.json` is what
//! MuPDF reads in them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_project::Uuid;
use fid_report::balloon::auto_text::{extract_pdf_page, AutoTextError, ExtractedPage, PageKind, SheetRect};
use fid_report::balloon::sheet::SheetId;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn extract(pdf: &[u8]) -> Result<ExtractedPage, AutoTextError> {
    let id = [0x01, 0x90, 0, 0, 0, 0x09, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 1];
    extract_pdf_page(SheetId::new(Uuid::from_bytes(id)).unwrap(), pdf, 0, true)
}

fn stream(dict: &str, content: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", content.len()).into_bytes();
    out.extend(content);
    out.extend(b"\nendstream");
    out
}

/// A page of 400 x 300 points with the objects 5 and up.
fn page(resources: &str, content: &str, more: &[Vec<u8>]) -> Vec<u8> {
    let page =
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R /Resources << {resources} >> >>");
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page.into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend_from_slice(more);
    file(&objects)
}

fn file(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (i, body) in objects.iter().enumerate() {
        table.push_str(&format!("{:010} 00000 n \n", out.len()));
        out.extend(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let at = out.len();
    out.extend(table.as_bytes());
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n", objects.len() + 1).as_bytes());
    out
}

/// Resources with a plain font /F.
const LATIN: &str = "/Font << /F << /Subtype /Type1 /BaseFont /Helvetica >> >>";

fn texts(page: &ExtractedPage) -> Vec<&str> {
    page.map.runs.iter().map(|r| r.text.untrusted_value().as_str()).collect()
}

/// Widths of the runs in 1/10 point.
fn widths(page: &ExtractedPage) -> Vec<i64> {
    page.map.runs.iter().map(|r| ((r.bbox.x1 - r.bbox.x0) * 720 + 1270) / 2540).collect()
}

fn one_font(font: &str, shown: &str, more: &[Vec<u8>]) -> ExtractedPage {
    let mut objects = vec![font.as_bytes().to_vec()];
    objects.extend_from_slice(more);
    extract(&page("/Font << /F 5 0 R >>", &format!("BT /F 10 Tf 50 100 Td {shown} ET"), &objects)).unwrap()
}

// ------------------------------------------------------------------ files of other programs

fn member<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(m) = v else { panic!("no object around {key}") };
    m.get(key).unwrap_or_else(|| panic!("no {key}"))
}

fn int(v: &CValue) -> i64 {
    match v {
        CValue::Num(n) => *n as i64,
        _ => panic!("no number: {v:?}"),
    }
}

#[test]
fn files_of_seven_writers_read_as_a_viewer_shows_them() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon/auto/producers");
    let seen = fid_canon::parse(&std::fs::read(dir.join("seen.json")).unwrap()).unwrap();
    let CValue::Obj(files) = &seen else { panic!("no files") };
    assert_eq!(files.len(), 7);
    let mut lines_read = 0;
    for (name, lines) in files {
        let got = extract(&std::fs::read(dir.join(name)).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(got.map.warnings.is_empty(), "{name}: {:?}", got.map.warnings);
        assert_eq!(got.map.page_kind, PageKind::Vector, "{name}");
        let CValue::Arr(lines) = lines else { panic!("no lines") };
        let mut used = 0;
        for line in lines {
            let CValue::Str(text) = member(line, "text") else { panic!("no text") };
            let CValue::Arr(sides) = member(line, "box") else { panic!("no box") };
            let want = SheetRect::new(int(&sides[0]), int(&sides[1]), int(&sides[2]), int(&sides[3]));
            let angle = int(member(line, "angle"));
            let within = |x: i64, y: i64| x > want.x0 && x < want.x1 && y > want.y0 && y < want.y1;
            let mut runs: Vec<_> = got
                .map
                .runs
                .iter()
                .filter(|r| within((r.bbox.x0 + r.bbox.x1) / 2, (r.bbox.y0 + r.bbox.y1) / 2))
                .collect();
            runs.sort_by_key(|r| if angle == 0 { r.bbox.x0 } else { -r.bbox.y1 });
            used += runs.len();
            let read: String = runs.iter().map(|r| r.text.untrusted_value().as_str()).collect();
            let solid = |t: &str| t.split_whitespace().collect::<String>();
            assert_eq!(solid(&read), solid(text), "{name}");
            // One run for a line, but for TeX, which writes each font and word on its own.
            if name != "pdftex.pdf" && name != "chromium.pdf" {
                assert_eq!(read, *text, "{name}");
                assert_eq!(runs.len(), 1, "{name}: {text}");
            }
            let edge = |f: fn(&SheetRect) -> i64, low: bool| {
                let all = runs.iter().map(|r| f(&r.bbox));
                if low { all.min() } else { all.max() }.unwrap()
            };
            for (got, want) in
                [(edge(|b| b.x0, true), want.x0), (edge(|b| b.x1, false), want.x1), (edge(|b| b.y1, false), want.y1)]
            {
                assert!((got - want).abs() <= 6, "{name}: {text}: {got} for {want}");
            }
            for run in &runs {
                assert!((run.angle_mdeg - i32::try_from(angle).unwrap()).abs() <= 30, "{name}: {}", run.angle_mdeg);
            }
            assert!(runs.iter().any(|r| (r.font_h_cmm - int(member(line, "size"))).abs() <= 2), "{name}");
            lines_read += 1;
        }
        assert_eq!(used, got.map.runs.len(), "{name}: every run is in one line");
    }
    assert_eq!(lines_read, 52);
}

/// Damaged files end with a result or an error, and soon. Bytes are changed at random, and the
/// streams are not compressed here, so that the damage reaches the fonts and the contents.
#[test]
fn damaged_files_end_soon() {
    let mut rng = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |n: usize| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        usize::try_from(rng % u64::try_from(n).unwrap()).unwrap()
    };
    let map = b"1 begincodespacerange <0000> <FFFF> endcodespacerange 2 beginbfrange <0010> <0019> <0030>
        <0020> <0021> [<00D8> <D83DDE00>] endbfrange 1 beginbfchar <0040> <00B1> endbfchar";
    let program = b"/Encoding 256 array dup 49 /Oslash put dup 50 /two put readonly def currentfile eexec";
    let objects = [
        b"<< /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>".to_vec(),
        b"<< /Subtype /CIDFontType2 /DW 500 /W [16 [400 600] 18 25 700 32 [1000]] >>".to_vec(),
        stream("", map),
        b"<< /Subtype /Type1 /FontDescriptor << /Flags 4 /FontFile 9 0 R >> /FirstChar 49 /Widths [300 400] >>".to_vec(),
        stream("", program),
        stream("/Subtype /Form /Matrix [1 0 0 1 5 5] /Resources << /XObject << /A 10 0 R >> >>", b"BT /G 9 Tf (12) Tj ET"),
        b"<< /Subtype /Type3 /FontMatrix [0.01 0 0 0.01 0 0] /FirstChar 49 /Widths [30] /Encoding << /Differences [49 /one /f_i] >> >>".to_vec(),
    ];
    let content =
        "q 1 0 0 1 9 9 cm BT /F 10 Tf 2 Tc 50 Tz 20 100 Td <00100020> Tj [(1) -300 <0040>] TJ /G 8 Tf (12) ' \
        /H 7 Tf 1 .5 -.5 1 3 4 Tm (12) Tj ET /A Do Q 10 10 30 20 re S BI /W 1 ID x EI 1 1 m 2 2 3 3 4 4 c 9 9 l s";
    let mut files = vec![page("/Font << /F 5 0 R /G 8 0 R /H 11 0 R >> /XObject << /A 10 0 R >>", content, &objects)];
    assert_eq!(texts(&extract(&files[0]).unwrap()).len(), 5);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon/auto/producers");
    files.extend(["chromium.pdf", "matplotlib_type3.pdf", "pdftex.pdf"].map(|n| std::fs::read(dir.join(n)).unwrap()));
    let pieces: [&[u8]; 10] = [b"999999999", b"-1", b"<<", b"]", b" 5 0 R ", b"<", b"(", b"/F", b"Do ", b"\xFF"];
    let mut read = 0;
    for round in 0..1500 {
        let mut file = files[if round % 4 == 0 { below(files.len()) } else { 0 }].clone();
        for _ in 0..=below(4) {
            let at = below(file.len());
            match below(3) {
                0 => file[at] = u8::try_from(below(256)).unwrap(),
                1 => {
                    let piece = pieces[below(pieces.len())];
                    let end = (at + piece.len()).min(file.len());
                    file.splice(at..end, piece[..end - at].iter().copied());
                }
                _ => {
                    let (from, len) = (below(file.len()), below(12));
                    let copied = file[from..(from + len).min(file.len())].to_vec();
                    let end = (at + copied.len()).min(file.len());
                    file.splice(at..end, copied[..end - at].iter().copied());
                }
            }
        }
        let begin = Instant::now();
        read += usize::from(extract(&file).is_ok());
        assert!(begin.elapsed() < Duration::from_secs(5), "round {round}: {:?}", begin.elapsed());
    }
    assert!(read > 250, "{read} files still read");
}

/// Numbers at the end of their range, and small files that make much.
#[test]
fn large_numbers_and_small_files_do_no_harm() {
    let font = |dict: &str, more: &[Vec<u8>]| {
        let mut objects = vec![format!("<< {dict} >>").into_bytes()];
        objects.extend_from_slice(more);
        extract(&page("/Font << /F 5 0 R >>", "BT /F 10 Tf <00000001> Tj ET", &objects)).unwrap();
    };
    font(
        "/Subtype /Type1 /ToUnicode 6 0 R",
        &[stream("", b"1 beginbfrange <FFFFFFFF> <FFFFFFFF> [<41> <42>] endbfrange")],
    );
    font(
        "/Subtype /Type1 /ToUnicode 6 0 R",
        &[stream("", b"2 beginbfrange <00> <FFFFFFFF> <41> <01> <FFFFFFFF> <42> endbfrange")],
    );
    font("/Subtype /Type0 /Encoding /Identity-H /DescendantFonts [<< /W [4294967295 [500 600]] >>]", &[]);
    font("/Subtype /Type1 /FirstChar 4294967295 /Widths [500 600]", &[]);
    font("/Subtype /Type1 /Encoding << /Differences [4294967295 /a /b] >>", &[]);
    let big = "9".repeat(50);
    let content = format!(
        "{big} 0 0 -{big} {big} 0 cm 0 0 {big} {big} re S -{big} 0 m {big} {big} l s \
         BT /F -{big} Tf {big} TL -{big} Tc {big} Tw {big} Tz {big} Ts [(1) -{big} (2) {big} (3)] TJ T* ET"
    );
    for media in ["[0 0 400 300]".to_string(), format!("[-{big} -{big} {big} {big}]")] {
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!("<< /Type /Page /MediaBox {media} /Rotate 90 /UserUnit {big} /Contents 4 0 R /Resources << {LATIN} >> >>").into_bytes(),
            stream("", content.as_bytes()),
        ];
        let _ = extract(&file(&objects));
    }

    let limit = |pdf: &[u8]| match extract(pdf) {
        Err(AutoTextError::LimitExceeded { limit, .. }) => limit,
        other => panic!("{other:?}"),
    };
    let many = |font: &str, count: usize, shared: Vec<u8>| {
        let names: String = (0..count).map(|i| format!("/F{i} {} 0 R ", i + 6)).collect();
        let used: String = (0..count).map(|i| format!("/F{i} 1 Tf ")).collect();
        let mut objects = vec![shared];
        objects.extend((0..count).map(|_| font.as_bytes().to_vec()));
        page(&format!("/Font << {names} >>"), &format!("BT {used} ET"), &objects)
    };
    let begin = Instant::now();
    // One code that stands for a long text is not read; one text of many characters is refused.
    let long = format!("1 beginbfchar <31> <{}> endbfchar", "0041".repeat(100_000));
    let font = format!("<< {PLAIN} /ToUnicode 6 0 R >>");
    let got = one_font(&font, &format!("({}) Tj", "1".repeat(400)), &[stream("", long.as_bytes())]);
    assert_eq!(texts(&got), ["\u{FFFD}".repeat(400)]);
    let spaces = format!("BT /F 10 Tf (1{0}) Tj (1{0}2) Tj ET", " ".repeat(300_000));
    assert_eq!(limit(&page(LATIN, &spaces, &[])), "run_length");
    let spaces = format!("BT /F 10 Tf (1{}) Tj ET", " ".repeat(300_000));
    assert_eq!(texts(&extract(&page(LATIN, &spaces, &[])).unwrap()), ["1"]);
    let blank = format!("BT /F 10 Tf ({}) Tj ET", " ".repeat(1_000_001));
    assert_eq!(limit(&page(LATIN, &blank, &[])), "glyphs");
    // Fonts that share their tables.
    let list = format!("[{}]", "1 ".repeat(90_000)).into_bytes();
    assert_eq!(limit(&many("<< /Subtype /Type1 /Widths 5 0 R >>", 20, list)), "font_entries");
    let map = format!("1 beginbfrange <0000> <FFFF> [{}] endbfrange", "<41>".repeat(60_000));
    assert_eq!(limit(&many("<< /Subtype /Type1 /ToUnicode 5 0 R >>", 40, stream("", map.as_bytes()))), "font_entries");
    assert_eq!(limit(&many("<< /Subtype /Type3 >>", 10_001, Vec::new())), "font_entries");
    // Streams that cannot be read count as well: here 4 MB each.
    let bad = stream("/Filter [/A85 /A85]", format!("{}\u{7f}", "z".repeat(1_000_000)).as_bytes());
    assert_eq!(limit(&many("<< /Subtype /Type1 /ToUnicode 5 0 R >>", 90, bad)), "stream_bytes");
    let long = stream("/Filter /A85", "z".repeat(4_300_000).as_bytes());
    assert_eq!(limit(&many("<< /Subtype /Type1 /ToUnicode 5 0 R >>", 1, long)), "stream_bytes");
    // 20 KB that could have become 16 MB.
    let bad = stream("/Filter /FlateDecode", &[[0x78, 0x9C, 0x07].as_slice(), &[0xFF; 20_000]].concat());
    assert_eq!(limit(&many("<< /Subtype /Type1 /ToUnicode 5 0 R >>", 20, bad)), "stream_bytes");
    // An object counts each time it is read.
    let names = format!("<< /Differences [({})] >>", "x".repeat(1_000_000)).into_bytes();
    assert_eq!(limit(&many("<< /Subtype /Type1 /Encoding 5 0 R >>", 300, names)), "object_bytes");
    // The codes of a simple font have one byte.
    let names = format!("<< {PLAIN} /Encoding << /Differences [{}] >> >>", "/a ".repeat(120_000));
    assert_eq!(texts(&one_font(&names, "(1) Tj", &[])), ["a"]);
    assert!(begin.elapsed() < Duration::from_secs(60), "{:?}", begin.elapsed());
}

/// What is used again is not read again: each of these would be over a limit.
#[test]
fn what_many_share_is_read_once() {
    let font = format!("<< {PLAIN} >>").into_bytes();
    let state = format!("<< /Font [6 0 R 20] /X ({}) >>", "x".repeat(400_000)).into_bytes();
    let used = "/G gs ".repeat(1_000);
    let got = extract(&page("/ExtGState << /G 5 0 R >>", &format!("BT {used} (1) Tj ET"), &[state, font]));
    assert_eq!(texts(&got.unwrap()), ["1"]);

    // A font of 50,000 entries that has no number of its own, so that only its place is known.
    let map = format!("1 beginbfrange <00> <FFFF> [{}] endbfrange", "<0041>".repeat(50_000));
    let map = stream("", map.as_bytes());
    let font = format!("<< {PLAIN} /ToUnicode 6 0 R >>");
    let fonts = format!("<< /F {font} /X ({}) >>", "x".repeat(3_000_000));
    let states = format!("<< /G << /Font [{font} 10] >> >>");
    for (shared, resources, set) in [
        (format!("<< /Font {fonts} >>"), "5 0 R", "/F 10 Tf"),
        (fonts, "<< /Font 5 0 R >>", "/F 10 Tf"),
        (format!("<< /ExtGState {states} >>"), "5 0 R", "/G gs"),
        (states, "<< /ExtGState 5 0 R >>", "/G gs"),
    ] {
        let mut objects = vec![shared.into_bytes(), map.clone()];
        let form = format!("/Subtype /Form /Resources {resources}");
        objects.extend((0..100).map(|_| stream(&form, format!("BT {set} (1) Tj ET").as_bytes())));
        let names: String = (0..100).map(|i| format!("/X{i} {} 0 R ", i + 7)).collect();
        let drawn: String = (0..100).map(|i| format!("/X{i} Do ")).collect();
        let got = extract(&page(&format!("/XObject << {names} >>"), &drawn, &objects));
        assert_eq!(texts(&got.unwrap_or_else(|e| panic!("{resources} {set}: {e}"))), ["A"; 100], "{resources} {set}");
    }
}

/// A file whose objects above the fourth are in a stream, each with the number that goes before it. `table` has
/// the numbers that the cross-reference table gives them.
fn packed(content: &str, table: &[u8], objects: &[(u32, String)]) -> Vec<u8> {
    let (mut head, mut body) = (String::new(), String::new());
    for (number, object) in objects {
        head.push_str(&format!("{number} {} ", body.len()));
        body.push_str(object);
        body.push(' ');
    }
    let plain = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /MediaBox [0 0 400 300] /Contents 4 0 R /Resources << /Font 5 0 R >> >>".to_vec(),
        stream("", content.as_bytes()),
    ];
    let holder = u8::try_from(5 + table.len()).unwrap();
    let packed = stream(&format!("/N {} /First {}", objects.len(), head.len()), format!("{head}{body}").as_bytes());
    let mut out = b"%PDF-1.7\n".to_vec();
    // Of each object: its number, the kind, and the offset or the stream and the place in it.
    let mut index = String::new();
    let mut entries = Vec::new();
    for (number, body) in (1..).zip(&plain).chain([(holder, &packed)]) {
        let at = u32::try_from(out.len()).unwrap().to_be_bytes();
        index.push_str(&format!("{number} 1 "));
        entries.extend([1, at[0], at[1], at[2], at[3], 0]);
        out.extend(format!("{number} 0 obj\n").as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    for (place, number) in (0..).zip(table) {
        index.push_str(&format!("{number} 1 "));
        entries.extend([2, 0, 0, 0, holder, place]);
    }
    let at = out.len();
    out.extend(b"200 0 obj\n");
    out.extend(stream(&format!("/Type /XRef /Size 201 /W [1 4 1] /Index [{index}] /Root 1 0 R"), &entries));
    out.extend(format!("\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    out
}

/// The number of an object in a stream of objects has to be the one that the table gives it.
#[test]
fn an_object_has_the_number_that_the_table_says() {
    let file = |number: u32| {
        let objects =
            [(5, "<< /F 6 0 R >>".to_string()), (number, format!("<< {PLAIN} /Encoding /WinAnsiEncoding >>"))];
        packed("BT /F 10 Tf (12.5) Tj ET", &[5, 6], &objects)
    };
    assert_eq!(texts(&extract(&file(6)).unwrap()), ["12.5"]);
    let error = extract(&file(8)).unwrap_err();
    assert_eq!(error.code(), "report.pdf_malformed");
    assert!(error.to_string().contains("object 8"), "{error}");
}

/// Objects count with what they need in memory, also those in a stream of objects.
#[test]
fn objects_in_a_stream_count_too() {
    let limit = |pdf: &[u8]| match extract(pdf) {
        Err(AutoTextError::LimitExceeded { limit, .. }) => limit,
        other => panic!("{other:?}"),
    };
    let fonts: String = (0..80).map(|i| format!("/F{i} {} 0 R ", i + 7)).collect();
    let used: String = (0..80).map(|i| format!("/F{i} 1 Tf ")).collect();
    let mut objects =
        vec![(5, format!("<< {fonts} >>")), (6, format!("<< /Differences [({})] >>", "x".repeat(3_500_000)))];
    objects.extend((7..87).map(|n| (n, "<< /Subtype /Type1 /Encoding 6 0 R >>".to_string())));
    let numbers: Vec<u8> = (5..87).collect();
    assert_eq!(limit(&packed(&format!("BT {used} ET"), &numbers, &objects)), "object_bytes");
    // 1 MB of empty dictionaries would need a hundred times as much.
    let many = format!("<< /X [{}] >>", "<<>>".repeat(250_000));
    assert_eq!(limit(&packed("BT ET", &[5], &[(5, many)])), "object_bytes");
}

// ------------------------------------------------------------------ characters

const PLAIN: &str = "/Type /Font /Subtype /TrueType /BaseFont /AAAAAA+Some";

#[test]
fn a_character_that_the_file_does_not_name_is_not_guessed() {
    let cases = [
        // (font, shown codes, text)
        ("<< /Subtype /Type1 /BaseFont /Helvetica >>", "<31 2E 35 20 A7>", "1.5 §"),
        ("<< /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>", "<D8 36 B1 B0 95>", "Ø6±°•"),
        ("<< /Subtype /Type1 /BaseFont /Helvetica /Encoding /MacRomanEncoding >>", "<AF 36 B1 A1>", "Ø6±°"),
        ("<< /Subtype /Type1 /BaseFont /Symbol >>", "<C6 31 B1 B0 57 6D>", "\u{2205}1\u{B1}\u{B0}\u{2126}\u{B5}"),
        ("<< /Subtype /Type1 /BaseFont /ZapfDingbats >>", "<31>", "\u{FFFD}"),
        // A ligature is written as its letters.
        (
            "<< /Subtype /Type1 /BaseFont /X /Encoding << /Differences [49 /fi /ffl /f_f_i.alt /f_nothing /_] >> >>",
            "<31 32 33 34 35>",
            "fifflffi\u{FFFD}\u{FFFD}",
        ),
        // A subset with its own numbering: 31 is not the digit one.
        ("<< /Subtype /TrueType /BaseFont /AAAAAA+Some /FontDescriptor << /Flags 4 >> >>", "<31 32>", "\u{FFFD}\u{FFFD}"),
        ("<< /Subtype /TrueType /BaseFont /AAAAAA+Some /FontDescriptor << /Flags 32 >> >>", "<31 32>", "12"),
        (
            "<< /Subtype /Type1 /BaseFont /X /Encoding << /Differences [1 /Oslash /six 49 /plusminus /uni2300 /u1F600 /two.alt /g17 /one] >> >>",
            "<01 02 31 32 33 34 35 36 37>",
            "Ø6±⌀😀2\u{FFFD}17",
        ),
        (
            "<< /Subtype /Type1 /BaseFont /X /FontDescriptor << /Flags 4 >> /Encoding << /BaseEncoding /WinAnsiEncoding /Differences [49 /nothing] >> >>",
            "<30 31 32>",
            "0\u{FFFD}2",
        ),
    ];
    for (font, shown, text) in cases {
        let got = one_font(font, &format!("{shown} Tj"), &[]);
        assert_eq!(texts(&got), [text], "{font}");
        let unreadable = got.map.warnings.iter().any(|w| w == "pdf_text_unreadable");
        assert_eq!(unreadable, text.contains('\u{FFFD}'), "{font}: {:?}", got.map.warnings);
    }
}

/// The codes of an embedded font may mean anything if neither the file nor its Type 1 program says so.
#[test]
fn the_encoding_of_an_embedded_font_is_not_guessed() {
    let none = "\u{FFFD}\u{FFFD}";
    for (font, text) in [
        ("/Subtype /Type1 /FontDescriptor << /Flags 32 /FontFile3 6 0 R >>", none),
        ("/Subtype /Type1 /FontDescriptor << /FontFile3 6 0 R >>", none),
        ("/Subtype /TrueType /FontDescriptor << /FontFile2 6 0 R >>", none),
        ("/Subtype /TrueType /FontDescriptor << /Flags 36 /FontFile2 6 0 R >>", none),
        // A Type 1 program that cannot be read.
        ("/Subtype /Type1 /FontDescriptor << /Flags 32 /FontFile 6 0 R >>", none),
        ("/Subtype /Type3 /FontMatrix [0.01 0 0 0.01 0 0]", none),
        ("/Subtype /Type1 /Encoding /MacExpertEncoding", none),
        ("/Subtype /Type1 /Encoding << /BaseEncoding /Other >>", none),
        // What is stated holds, and a TrueType font that says that it is not symbolic is standard.
        ("/Subtype /TrueType /FontDescriptor << /Flags 32 /FontFile2 6 0 R >>", "12"),
        ("/Subtype /Type1 /FontDescriptor << /FontFile3 6 0 R >> /Encoding << /Differences [49 /Oslash] >>", "Ø\u{FFFD}"),
        ("/Subtype /TrueType /FontDescriptor << /FontFile2 6 0 R >> /Encoding << /Differences [49 /Oslash] >>", "Ø2"),
        (
            "/Subtype /TrueType /FontDescriptor << /Flags 4 /FontFile2 6 0 R >> /Encoding << /Differences [49 /Oslash] >>",
            "Ø\u{FFFD}",
        ),
        ("/Subtype /Type1 /FontDescriptor << /FontFile3 6 0 R >> /Encoding /WinAnsiEncoding", "12"),
    ] {
        let got = one_font(&format!("<< /BaseFont /ABCDEF+X {font} >>"), "(12) Tj", &[stream("/Filter /X", b"")]);
        assert_eq!(texts(&got), [text], "{font}");
    }
}

/// Fonts in which a letter or digit is a picture.
#[test]
fn a_picture_is_not_read_as_a_letter() {
    let map = stream("", b"2 beginbfrange <6E> <6E> <006E> <6F> <6F> <2300> endbfrange");
    for (name, more, shown, text) in [
        ("AMGDT", "/Encoding /WinAnsiEncoding", "(n) Tj", "\u{FFFD}"),
        ("ABCDEF+AIGDT", "/Encoding /WinAnsiEncoding /ToUnicode 6 0 R", "(no n) Tj", "\u{FFFD}⌀ \u{FFFD}"),
        ("Wingdings-Regular", "/Encoding /WinAnsiEncoding", "(1) Tj", "\u{FFFD}"),
        ("Webdings", "/Encoding /WinAnsiEncoding", "(1) Tj", "\u{FFFD}"),
        ("ZapfDingbats", "/Encoding /WinAnsiEncoding", "(34) Tj", "\u{FFFD}\u{FFFD}"),
        // Viewers read another encoding of Symbol in two ways, unless it says the same.
        ("Symbol", "/Encoding /WinAnsiEncoding", "(m61) Tj", "\u{FFFD}61"),
    ] {
        let got =
            one_font(&format!("<< /Subtype /Type1 /BaseFont /{name} {more} >>"), shown, std::slice::from_ref(&map));
        assert_eq!(texts(&got), [text], "{name}");
        assert_eq!(got.map.warnings, ["pdf_text_unreadable"], "{name}");
    }
    // The letters in front of the name are random, and headings are no dings.
    for name in ["ABGDTX+ArialMT", "ABCDEF+CorpHeadings-Bold"] {
        let font = format!("<< /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>");
        assert_eq!(texts(&one_font(&font, "(12.5) Tj", &[])), ["12.5"], "{name}");
    }
}

#[test]
fn a_minus_sign_stays_one() {
    let map = stream("", b"1 beginbfchar <2D> <00AD> endbfchar");
    let got = one_font(&format!("<< {PLAIN} /ToUnicode 6 0 R /Encoding /WinAnsiEncoding >>"), "(-0.02) Tj", &[map]);
    assert_eq!(texts(&got), ["-0.02"]);
}

#[test]
fn a_font_that_is_not_there_is_not_read() {
    let symbol = b"<< /Subtype /Type1 /BaseFont /Symbol >>".to_vec();
    for (resources, shown, text) in [
        ("", "/F 10 Tf (12) Tj", "\u{FFFD}\u{FFFD}"),
        ("/Font << /F 99 0 R >>", "/F 10 Tf (12) Tj", "\u{FFFD}\u{FFFD}"),
        ("/Font << /F 5 0 R >>", "(12) Tj", "\u{FFFD}\u{FFFD}"),
        // A graphics state may bring a font.
        ("/ExtGState << /G << /Font [5 0 R 20] >> /H << /LW 1 >> >>", "/F 10 Tf /G gs /H gs /X gs (a) Tj", "α"),
        // Names that differ in a byte that is no UTF-8.
        ("/Font << /F#E8 5 0 R /F#E9 << /Subtype /Type1 /BaseFont /Helvetica >> >>", "/F#E8 10 Tf (a) Tj", "α"),
    ] {
        let got =
            extract(&page(resources, &format!("BT 50 100 Td {shown} ET"), std::slice::from_ref(&symbol))).unwrap();
        assert_eq!(texts(&got), [text], "{resources}");
        if text == "α" && resources.contains("ExtGState") {
            assert_eq!(got.map.runs[0].font_h_cmm, 706, "20 points");
        }
    }
    // A form whose resources lack the font has that of the page.
    let form = stream("/Subtype /Form /Resources << /Font << /G 5 0 R >> >>", b"BT /F 10 Tf (a) Tj ET");
    let got = extract(&page("/Font << /F 5 0 R >> /XObject << /A 6 0 R >>", "/A Do", &[symbol.clone(), form])).unwrap();
    assert_eq!(texts(&got), ["α"]);

    // A table of contents of the file that leads to another object.
    let mut wrong = page("/Font << /F 5 0 R >>", "BT /F 10 Tf (a) Tj ET", &[symbol]);
    let at = wrong.windows(7).position(|w| w == b"5 0 obj").unwrap();
    wrong[at] = b'6';
    assert_eq!(extract(&wrong).unwrap_err().code(), "report.pdf_malformed");
}

#[test]
fn later_ranges_go_before_earlier_ones() {
    let read = |map: &[u8], shown: &str| {
        let font = format!("<< {PLAIN} /Encoding /WinAnsiEncoding /ToUnicode 6 0 R >>");
        let got = one_font(&font, &format!("({shown}) Tj"), &[stream("", map)]);
        (texts(&got)[0].to_string(), got.map.warnings)
    };
    let one = |map: &[u8], shown: &str| read(map, shown).0;
    // A range within another leaves what is after it.
    assert_eq!(one(b"2 beginbfrange <31> <3A> <0030> <34> <34> <002E> endbfrange", "23456"), "12.45");
    assert_eq!(one(b"2 beginbfrange <31> <3A> <0030> <31> <32> <0041> endbfrange", "12345"), "AB234");
    assert_eq!(one(b"2 beginbfrange <31> <35> <0030> <33> <37> <0041> endbfrange", "1234567"), "01ABCDE");
    assert_eq!(one(b"3 beginbfrange <31> <32> <0030> <34> <35> <0030> <31> <39> <0041> endbfrange", "12345"), "ABCDE");
    assert_eq!(one(b"2 beginbfrange <33> <39> <0030> <31> <34> <0041> endbfrange", "12345"), "ABCD2");
    assert_eq!(one(b"2 beginbfrange <31> <39> <0041> <35> <32> <0030> endbfrange", "15"), "AE");
    // The same for widths.
    let descendant = b"<< /Subtype /CIDFontType2 /W [0 100 500 18 [300]] >>".to_vec();
    let font = "<< /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [6 0 R] >>";
    assert_eq!(widths(&one_font(font, "<0011 0012 0013 0014 0065> Tj", &[descendant])), [280]);

    // The name of a glyph in place of its code, and characters that nobody sees.
    let named = b"3 beginbfchar <31> /Oslash <32> /nothing <33> <0034> endbfchar";
    assert_eq!(one(named, "123"), "Ø\u{FFFD}4");
    // The name of an old-style digit says more than its private code.
    let font = format!("<< {PLAIN} /Encoding << /BaseEncoding /WinAnsiEncoding /Differences [49 /one.taboldstyle] >> /ToUnicode 6 0 R >>");
    let private = b"2 beginbfchar <31> <F731> <32> <F732> endbfchar";
    assert_eq!(texts(&one_font(&font, "(123) Tj", &[stream("", private)])), ["1\u{FFFD}3"]);
    let unseen = b"5 beginbfchar <31> <0001> <32> <000D> <33> <F06E> <34> <FFFF> <35> <D800> endbfchar";
    let (text, warnings) = read(unseen, "123456");
    assert_eq!(
        (text.as_str(), warnings),
        ("\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}6", vec!["pdf_text_unreadable".into()])
    );
}

#[test]
fn a_unicode_map_goes_before_the_encoding() {
    let map = b"/CIDInit /ProcSet findresource begin begincmap 1 begincodespacerange<00><FF>endcodespacerange
        2 beginbfchar<31><00D8>
        % <32> <0041> is a comment
        <33> <0031002E0035> endbfchar
        3 beginbfrange <41> <43> <2300> <50><52>[<0058><00B1><0059 005A>] <60> <62> <D83DDE00>
        endbfrange 1 beginbfchar <70> <0000> endbfchar endcmap";
    let font = format!("<< {PLAIN} /Encoding /WinAnsiEncoding /ToUnicode 6 0 R >>");
    let got = one_font(&font, "<31 32 33 41 42 43 50 51 52 61 70> Tj", &[stream("", map)]);
    assert_eq!(texts(&got), ["Ø21.5⌀⌁⌂X±YZ😁p"]);
    // A map that cannot be read leaves the encoding, and a warning.
    for broken in [stream("/Filter /LZWDecode", b"x"), b"(text)".to_vec()] {
        let got = one_font(&font, "<31 32> Tj", &[broken]);
        assert_eq!((texts(&got), &got.map.warnings[..]), (vec!["12"], &["pdf_font_damaged".to_string()][..]));
    }
    assert_eq!(texts(&one_font(&font, "<31 32> Tj", &[stream("", b"1 beginbfrange <31> <32>")])), ["12"]);
}

#[test]
fn a_composite_font_has_codes_of_more_than_one_byte() {
    let descendant = |more: &str| format!("<< /Subtype /CIDFontType2 /BaseFont /S {more} >>").into_bytes();
    let unicode = stream("", b"2 beginbfrange <0010> <0019> <0030> <0020> <0020> <00D8> endbfrange");
    let font = "<< /Type /Font /Subtype /Type0 /BaseFont /S /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>";
    let widths_of = "/DW 500 /W [16 [400 600] 18 25 700 32 [1000]]";
    let got = one_font(font, "<0020 0010 0011 0012> Tj", &[descendant(widths_of), unicode.clone()]);
    assert_eq!(texts(&got), ["Ø012"]);
    assert_eq!(widths(&got), [270]);
    // Word spacing is for the code 32 of one byte.
    assert_eq!(widths(&one_font(font, "9 Tw <0010 0020 0010> Tj", &[descendant(widths_of), unicode.clone()])), [180]);
    // Without a width list every character is as wide as the font says, or one em.
    for (more, width) in [("/DW 500", 100), ("", 200)] {
        assert_eq!(widths(&one_font(font, "<0010 0011> Tj", &[descendant(more), unicode.clone()])), [width]);
    }

    // No map to Unicode: the numbers of the glyphs say nothing.
    let bare = font.replace(" /ToUnicode 7 0 R", "");
    let got = one_font(&bare, "<0020 0010> Tj", &[descendant(widths_of)]);
    assert_eq!(texts(&got), ["\u{FFFD}\u{FFFD}"]);
    assert_eq!(widths(&got), [140]);

    // An encoding in the file with codes of one and two bytes.
    let own =
        "<< /Type /Font /Subtype /Type0 /BaseFont /S /Encoding 8 0 R /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>";
    let encoding = stream(
        "/Type /CMap",
        b"2 begincodespacerange <00> <7F> <8140> <9FFC> endcodespacerange
          1 begincidrange <30> <39> 16 endcidrange 1 begincidchar <8150> 32 endcidchar",
    );
    let unicode = stream("", b"2 beginbfrange <30> <39> <0030> <8150> <8150> <00D8> endbfrange");
    let got = one_font(own, "<8150 30 31 32> Tj", &[descendant(widths_of), unicode, encoding]);
    assert_eq!(texts(&got), ["Ø012"]);
    assert_eq!(widths(&got), [270]);
}

/// Symbol has an encoding of its own, also as a subset, whose name begins with six letters.
#[test]
fn a_symbol_font_is_known_by_its_name() {
    for (name, text) in [("Symbol", "α±"), ("ABCDEF+SymbolMT", "α±"), ("ABCDEF+Courier", "añ")] {
        let encoding = if name.contains("Symbol") { "" } else { "/Encoding /WinAnsiEncoding" };
        let code = if name.contains("Symbol") { "B1" } else { "F1" };
        let font = format!("<< /Subtype /Type1 /BaseFont /{name} {encoding} >>");
        assert_eq!(texts(&one_font(&font, &format!("<61 {code}> Tj"), &[])), [text], "{name}");
    }
}

#[test]
fn a_type_1_font_program_states_its_encoding() {
    let program =
        b"%!PS-AdobeFont-1.0: X\n/FontName /X def\n/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n\
        dup 1 /plusminus put\ndup 49 /Oslash put\nreadonly def\ncurrentfile eexec dup 50 /two put";
    let font = format!("<< {PLAIN} /FontDescriptor << /Flags 4 /FontFile 6 0 R >> >>");
    assert_eq!(texts(&one_font(&font, "<31 01 32> Tj", &[stream("", program)])), ["Ø±\u{FFFD}"]);
    let standard = b"/Encoding StandardEncoding def currentfile eexec";
    assert_eq!(texts(&one_font(&font, "<31 E9> Tj", &[stream("", standard)])), ["1Ø"]);
}

// ------------------------------------------------------------------ widths

#[test]
fn a_text_is_as_wide_as_its_characters() {
    let listed = format!("<< {PLAIN} /Encoding /WinAnsiEncoding /FirstChar 49 /Widths [300 1000 6 0 R] >>");
    let number = [b"400".to_vec()];
    for (shown, width) in [
        ("(1) Tj", 30),
        ("(12) Tj", 130),
        ("(123) Tj", 170),
        // Character spacing is between the characters, and word spacing at spaces; 4 has no width.
        ("2 Tc (12) Tj", 150),
        ("3 Tw (1 2) Tj", 160),
        ("50 Tz (12) Tj", 65),
        ("50 Tz 2 Tc (12) Tj", 75),
        // Numbers between strings move back, in 1/1000 em.
        ("[(1) 100 (2)] TJ", 120),
        ("[(1) -200 (2)] TJ", 150),
        ("[-500 (12) -500] TJ", 130),
        // Spaces at the ends are no part of the text.
        ("(  12  ) Tj", 130),
    ] {
        let got = one_font(&listed, shown, &number);
        assert_eq!(widths(&got), [width], "{shown}");
    }
    // A Type 3 font has its own units.
    let own_units = "<< /Subtype /Type3 /FontMatrix [0.01 0 0 0.01 0 0] /FirstChar 49 /Widths [30 100] /Encoding << /Differences [49 /one /two] >> >>";
    let got = one_font(own_units, "(12) Tj", &[]);
    assert_eq!((texts(&got), widths(&got)), (vec!["12"], vec![130]));
    // Its glyphs may go down, where the text is turned as well: the box is above the baseline.
    let turned = own_units.replace("0.01 0 0]", "-0.01 0 0]");
    let box_of = |font: &str, shown: &str| one_font(font, shown, &[]).map.runs[0].bbox;
    assert_eq!(box_of(&turned, "1 0 0 -1 50 100 Tm (12) Tj"), box_of(own_units, "(12) Tj"));
    // A code without a width of its own.
    let missing = format!(
        "<< {PLAIN} /Encoding /WinAnsiEncoding /FirstChar 49 /Widths [300] /FontDescriptor << /MissingWidth 700 >> >>"
    );
    assert_eq!(widths(&one_font(&missing, "(12) Tj", &[])), [100]);
    // The standard fonts come without widths: Adobe's published ones.
    let less = "<< /Subtype /Type1 /BaseFont /Helvetica /Encoding << /Differences [49 /lessequal /Abreve] >> >>";
    assert_eq!(widths(&one_font(less, "(12) Tj", &[])), [122]);
    for (name, width) in [
        ("Helvetica", 33 + 22 + 94 + 55 + 58),
        ("Helvetica-Bold", 33 + 27 + 94 + 55 + 58),
        ("ArialMT", 33 + 22 + 94 + 55 + 58),
        ("ABCDEF+TimesNewRomanPS-BoldItalicMT", 25 + 27 + 88 + 50 + 57),
        ("Times-Roman", 25 + 27 + 94 + 50 + 56),
        ("Courier-Bold", 300),
    ] {
        let font = format!("<< /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>");
        // space, i, W, 1, plusminus; a character before the space, so that it counts
        let got = one_font(&font, "<31 20 69 57 31 B1> Tj", &[]);
        let one = widths(&one_font(&font, "(1) Tj", &[]))[0];
        assert!((widths(&got)[0] - one - width).abs() <= 4, "{name}: {} for {width}", widths(&got)[0] - one);
    }
}

#[test]
fn the_next_text_begins_where_the_last_one_ends() {
    let listed = format!("<< {PLAIN} /Encoding /WinAnsiEncoding /FirstChar 49 /Widths [300 1000 400] >>");
    let starts = |shown: &str| -> Vec<(String, i64)> {
        let got = one_font(&listed, shown, &[]);
        texts(&got)
            .iter()
            .map(|t| t.to_string())
            .zip(got.map.runs.iter().map(|r| (r.bbox.x0 * 720 + 1270) / 2540))
            .collect()
    };
    let at = |list: &[(&str, i64)]| list.iter().map(|(t, x)| (t.to_string(), *x)).collect::<Vec<_>>();
    assert_eq!(starts("(1) Tj (2) Tj"), at(&[("1", 500), ("2", 530)]));
    assert_eq!(starts("2 Tc (1) Tj (2) Tj"), at(&[("1", 500), ("2", 550)]));
    assert_eq!(starts("[(1) -600] TJ (2) Tj"), at(&[("1", 500), ("2", 590)]));
    // Invisible text moves on too.
    assert_eq!(starts("3 Tr (1) Tj 0 Tr (2) Tj"), at(&[("2", 530)]));
    assert_eq!(starts("7 Tr (1) Tj 2 Tr (2) Tj"), at(&[("2", 530)]));
    // A gap as wide as a narrow space is one; a whole em, or a step back by half an em, begins another text.
    assert_eq!(starts("[(1) -149 (2)] TJ"), at(&[("12", 500)]));
    assert_eq!(starts("[(1) -150 (2)] TJ"), at(&[("1 2", 500)]));
    assert_eq!(starts("[(1) -100 -50 (2)] TJ"), at(&[("1 2", 500)]));
    assert_eq!(starts("[(1) 499 (2)] TJ"), at(&[("12", 500)]));
    assert_eq!(starts("[(2) 500 (1)] TJ"), at(&[("2", 500), ("1", 550)]));
    assert_eq!(starts("[(1 ) -500 (2)] TJ"), at(&[("1 2", 500)]));
    assert_eq!(starts("[(1) -1000 (2)] TJ"), at(&[("1", 500), ("2", 630)]));
    assert_eq!(starts("[(2) 2000 (1)] TJ"), at(&[("1", 400), ("2", 500)]));
}

/// Two numbers are never read as one, nor one as two.
#[test]
fn numbers_stay_apart() {
    let font = "<< /Subtype /Type1 /BaseFont /Helvetica >>";
    for (shown, text) in [
        // As pdfTeX sets a tight line, and the space of Calibri.
        ("[(DRILL) -222 (10) -222 (20)] TJ", "DRILL 10 20"),
        ("[(R2) -226 (4) -226 (HOLES)] TJ", "R2 4 HOLES"),
        // The same spacing after every character is no gap, whatever it is.
        ("2 Tc (12.5) Tj", "12.5"),
        ("5 Tc (12.5) Tj", "12.5"),
        ("2 Tc [(12) -20 (.5)] TJ", "12.5"),
        ("2 Tc [(10) -200 (20)] TJ", "10 20"),
        ("-1 Tc [(10) -260 (20)] TJ", "10 20"),
        // It closes the gaps or makes up for a step back.
        ("-2 Tc [(1) -250 (2) -250 (.5)] TJ", "12.5"),
        ("5 Tc [(1) 500 (2) 500 (.) 500 (5)] TJ", "12.5"),
        // What is left of it where characters are placed by hand.
        ("5 Tc [(1) 500 (2) 250 (3) 500 (.) 500 (5)] TJ", "12 3.5"),
        ("3 Tc [(1) 300 (2) 50 (3) 300 (.) 300 (5)] TJ", "12 3.5"),
        ("2 Tc [(1) 20 (2) 20 (.5)] TJ", "12.5"),
        // It is a gap also where there is no number.
        ("3 Tc [(1) 300 (02) 300 (0)] TJ", "10 20"),
        ("2 Tc [(1) 200 (0) (2) 200 (0)] TJ", "10 20"),
        ("3 Tc [(1) 300 (2) 300 (.) 300 (54) 300 (.) 300 (5)] TJ", "12.5 4.5"),
        ("3 Tc [(1) 300 (0) 20 (2) 20 (0) 20 (3)] TJ", "10 2 0 3"),
        // One number that takes back more than the spacing says nothing of the others.
        ("0.5 Tc [(1) 200 (2) -120 (3) -120 (4)] TJ", "1234"),
        // It is in units of the text, not of the font.
        ("/F 1 Tf 10 0 0 10 50 100 Tm 0.2 Tc [(10) -200 (20)] TJ", "10 20"),
        ("/F 1 Tf 10 0 0 10 50 100 Tm -0.2 Tc [(1) -250 (2)] TJ", "12"),
        ("/F -10 Tf -2 Tc [(1) -100 (2)] TJ", "12"),
        ("/F 0 Tf 2 Tc [(1) -300 (2)] TJ", "1 2"),
    ] {
        assert_eq!(texts(&one_font(font, shown, &[])), [text], "{shown}");
    }
    // Characters that are an em apart are in two columns.
    assert_eq!(texts(&one_font(font, "10 Tc (12) Tj", &[])), ["1", "2"]);
    // In a narrow font a narrow gap is a space: 0.75 of its own.
    let narrow = |map: &str| format!("<< {PLAIN} /FirstChar 32 /Widths [120] {map} >>");
    for (font, shown, text) in [
        (narrow("/Encoding /WinAnsiEncoding"), "[(1) -90 (2)] TJ", "1 2"),
        (narrow("/Encoding /WinAnsiEncoding"), "[(1) -89 (2)] TJ", "12"),
        (narrow("/ToUnicode 6 0 R"), "[(1) -90 (2)] TJ", "1 2"),
        // But not less than 0.08 em.
        (narrow("/Encoding /WinAnsiEncoding").replace("120", "40"), "[(1) -79 (2) -80 (3)] TJ", "12 3"),
    ] {
        let map = stream("", b"1 beginbfrange <20> <39> <0020> endbfrange");
        assert_eq!(texts(&one_font(&font, shown, &[map])), [text], "{font} {shown}");
    }
}

// ------------------------------------------------------------------ forms, images and paths

#[test]
fn what_a_form_draws_is_on_the_page() {
    let font = |name: &str| format!("<< /Subtype /Type1 /BaseFont /{name} >>").into_bytes();
    let resources = "/Font << /F 5 0 R >> /XObject << /A 7 0 R /B 8 0 R >>";
    let outer = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [0 1 -1 0 0 0] /Resources << /Font << /F 6 0 R >> /XObject << /B 8 0 R >> >>",
        b"BT /F 10 Tf (OUT) Tj ET q 1 0 0 1 50 0 cm /B Do Q Q Q 2 0 0 2 0 0 cm 0 0 40 20 re",
    );
    // No resources of its own: those of what draws it.
    let inner = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", b"BT /F 10 Tf (IN) Tj ET 0 0 40 20 re S");
    let content = "q 1 0 0 1 100 50 cm /A Do Q BT /F 10 Tf 200 100 Td (PAGE) Tj /B Do ET 10 10 m";
    let got = extract(&page(resources, content, &[font("Courier"), font("Helvetica"), outer, inner])).unwrap();
    let places: Vec<(&str, [i64; 4], i32)> = got
        .map
        .runs
        .iter()
        .map(|r| {
            let b = [r.bbox.x0, r.bbox.y0, r.bbox.x1, r.bbox.y1].map(|c| (c * 720 + 1270) / 2540);
            (r.text.untrusted_value().as_str(), b, r.angle_mdeg)
        })
        .collect();
    // Tenths of a point, downwards. OUT and IN in Helvetica, turned; PAGE and the second IN in Courier.
    assert_eq!(
        places,
        [
            ("IN", [920, 1900, 1020, 2000], 90_000),
            ("PAGE", [2000, 1920, 2240, 2020], 0),
            ("OUT", [920, 2289, 1020, 2500], 90_000),
            ("IN", [0, 2920, 120, 3020], 0),
        ]
    );
    assert_eq!(got.map.frame_boxes.len(), 2, "a path ends with the form");
}

/// What a form does to the graphics state, the text state and the path has no effect on the page.
#[test]
fn a_form_leaves_the_page_as_it_was() {
    let font = b"<< /Subtype /Type1 /BaseFont /Courier >>".to_vec();
    let form = stream("/Subtype /Form", b"2 0 0 2 9 9 cm BT /F 30 Tf 4 Tc 50 Tz 3 Tr 70 70 Td ET q 0 0 m 90 90 l");
    let read = |content: &str| {
        let got =
            extract(&page("/Font << /F 5 0 R >> /XObject << /A 6 0 R >>", content, &[font.clone(), form.clone()]));
        let got = got.unwrap();
        let places: Vec<_> = got.map.runs.iter().map(|r| (r.text.clone(), r.bbox, r.angle_mdeg)).collect();
        (places, got.map.frame_boxes.clone())
    };
    let content = "BT /F 10 Tf 50 100 Td (A) Tj @ 0 -20 Td (B) Tj ET @ BT 10 10 Td (C) Tj ET @ 20 20 30 10 re S";
    let without = read(&content.replace('@', ""));
    assert_eq!((without.0.len(), without.1.len()), (3, 1));
    assert_eq!(read(&content.replace('@', "/A Do")), without);
}

#[test]
fn forms_end() {
    let form = |content: &str| {
        stream("/Subtype /Form /BBox [0 0 9 9] /Resources << /XObject << /A 5 0 R /B 6 0 R >> >>", content.as_bytes())
    };
    let resources = "/XObject << /A 5 0 R /B 6 0 R >>";
    let limit = |pdf: &[u8]| match extract(pdf) {
        Err(AutoTextError::LimitExceeded { limit, .. }) => limit,
        other => panic!("{other:?}"),
    };
    assert_eq!(limit(&page(resources, "/A Do", &[form("/B Do"), form("/A Do")])), "form_depth");
    // Each form draws the next one ten times: 10^10 in all.
    let chain: Vec<Vec<u8>> = (6..16)
        .map(|next| {
            stream(
                &format!("/Subtype /Form /Resources << /XObject << /A {next} 0 R >> >>"),
                format!("{}{}", "/A Do ".repeat(10), " ".repeat(2000)).as_bytes(),
            )
        })
        .collect();
    let begin = Instant::now();
    assert!(["stream_bytes", "operators"].contains(&limit(&page("/XObject << /A 5 0 R >>", "/A Do", &chain))));
    assert!(begin.elapsed() < Duration::from_secs(20), "{:?}", begin.elapsed());
}

#[test]
fn an_image_in_the_content_is_no_text() {
    let content =
        "BT /F 10 Tf (A) Tj ET BI /W 4 /H 4 /BPC 8 /CS /G ID \u{1}(EI ET (\u{2} BT (X) Tj EI\nBT /F 10 Tf (B) Tj ET";
    let got = extract(&page(LATIN, content, &[])).unwrap();
    assert_eq!(texts(&got), ["A", "B"]);
    assert_eq!(got.map.page_kind, PageKind::Mixed);
    // The data ends at EI as a word of its own.
    let content = "BT /F 10 Tf BI /W 4 /H 4 ID \u{1} EIx (X) Tj\nEI (B) Tj ET";
    assert_eq!(texts(&extract(&page(LATIN, content, &[])).unwrap()), ["B"]);
    let got = extract(&page("", "BI /W 4 /H 4 ID \u{1}\u{2}", &[])).unwrap();
    assert_eq!(got.map.page_kind, PageKind::RasterOnly);
}

/// Each word of a text has its place: from its first letter to its last one. With more words than are kept, the
/// drawing is not known in whole.
#[test]
fn a_text_has_the_places_of_its_words() {
    let font = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Courier >> >>";
    let got =
        extract(&page(font, "BT /F1 10 Tf 10 50 Td (AB  C D) Tj ET BT /F1 10 Tf 10 20 Td (ABC) Tj ET", &[])).unwrap();
    assert_eq!(texts(&got), ["AB  C D", "ABC"]);
    // Each letter is 6 points wide, which is 2.1167 mm.
    let place = |w: &SheetRect| (w.x0, w.x1);
    let at = |from: i64, to: i64| (353 + from * 2117 / 10, 353 + to * 2117 / 10);
    let words: Vec<(i64, i64)> = got.words[&1].iter().map(place).collect();
    let near = |(a, b): ((i64, i64), (i64, i64))| (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1;
    assert!(words.len() == 3 && words.iter().copied().zip([at(0, 2), at(4, 5), at(6, 7)]).all(near), "{words:?}");
    assert!(got.words.len() == 1 && !got.segments_cut);

    let many = |n: usize| {
        let text = format!("({}) Tj ", "A ".repeat(1_000));
        extract(&page(font, &format!("BT /F1 1 Tf 10 50 Td {} ET", text.repeat(n)), &[])).unwrap().segments_cut
    };
    assert_eq!([many(300), many(301)], [false, true]);
}

#[test]
fn a_curve_ends_where_the_next_line_begins() {
    let got = extract(&page("", "10 10 m 20 10 20 20 30 30 c 60 30 l 70 40 80 50 v 80 90 l S", &[])).unwrap();
    let ends: Vec<[i64; 4]> =
        got.segments.iter().map(|s| [s.x0, s.y0, s.x1, s.y1].map(|c| (c * 72 + 1270) / 2540)).collect();
    // Each curve is two lines through its middle.
    let curves = [[10, 290, 20, 284], [20, 284, 30, 270], [60, 270, 66, 264], [66, 264, 80, 250]];
    let want = [curves[0], curves[1], [30, 270, 60, 270], curves[2], curves[3], [80, 250, 80, 210]];
    assert_eq!(ends, want);
    assert_eq!(got.map.frame_boxes.len(), 1);
}

/// What is not drawn, such as the edge of an area to draw in, and an area behind something are no lines.
#[test]
fn only_what_is_drawn_is_a_line() {
    let lines = |content: &str| extract(&page("", content, &[])).unwrap().segments.len();
    assert_eq!(lines("10 10 50 20 re W n 10 50 m 60 50 l S"), 1);
    assert_eq!(lines("10 10 50 20 re f 10 50 m 60 50 l S"), 1);
    assert_eq!(lines("10 10 50 20 re B"), 4);
    // A thin area is a line, and a filled shape can be a letter.
    assert_eq!(lines("10 10 50 0.5 re f"), 4);
    assert_eq!(lines("10 10 m 20 30 l 30 10 l h f"), 3);
}

// ------------------------------------------------------------------ filters

#[test]
fn text_filters_come_before_compression() {
    let plain = "BT /F 10 Tf (12.5) Tj ET";
    let a85: String = ascii85(plain.as_bytes()) + "~>";
    let of = |filter: &str, data: &[u8]| {
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!("<< /Type /Page /MediaBox [0 0 400 300] /Contents 4 0 R /Resources << {LATIN} >> >>").into_bytes(),
            stream(filter, data),
            b"[/ASCII85Decode]".to_vec(),
        ];
        extract(&file(&objects))
    };
    for filter in ["/Filter [/ASCII85Decode]", "/Filter /A85", "/Filter 5 0 R"] {
        assert_eq!(texts(&of(filter, a85.as_bytes()).unwrap()), ["12.5"], "{filter}");
    }
    // The last group may be of one to four bytes; the operator at the end needs all of them.
    for spaces in 0..4 {
        let data = ascii85(format!("{}BT /F 10 Tf (12.5) Tj", " ".repeat(spaces)).as_bytes()) + "~>";
        assert_eq!(texts(&of("/Filter /A85", data.as_bytes()).unwrap()), ["12.5"], "{spaces}");
    }
    let hexed: String = plain.bytes().map(|b| format!("{b:02x} ")).collect();
    assert_eq!(texts(&of("/Filter /ASCIIHexDecode", (hexed + ">zz").as_bytes()).unwrap()), ["12.5"]);
    let twice: String = a85.bytes().map(|b| format!("{b:02X}")).collect();
    assert_eq!(texts(&of("/Filter [/AHx /A85]", twice.as_bytes()).unwrap()), ["12.5"]);
    for (filter, data) in [("/Filter /A85", "uuuuu~>"), ("/Filter /A85", "\u{7f}"), ("/Filter /LZWDecode", "x")] {
        assert_eq!(of(filter, data.as_bytes()).unwrap_err().code(), "report.pdf_malformed", "{filter} {data}");
    }

    // By Python's zlib: the plain text, and the same in five rows of three columns of two colours, with
    // each of the five PNG filters once (read by Pillow as an image as well).
    let bytes = |hex: &str| -> Vec<u8> {
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    };
    let flate = bytes("789c730a51d07753303450084953d03034d233d55408c952700d010040a70555");
    let rows = bytes("789c63700a51d0775360343478afe27686e93ba3d0adf39ccc3c368ef7bf19b0309cd9c6c0700600b7a70b74");
    let predicted = "/DecodeParms << /Predictor 15 /Colors 2 /Columns 3 >>";
    assert_eq!(texts(&of("/Filter /FlateDecode", &flate).unwrap()), ["12.5"]);
    assert_eq!(texts(&of(&format!("/Filter /FlateDecode {predicted}"), &rows).unwrap()), ["12.5"]);
    let both = predicted.replace("<<", "[null <<").replace(">>", ">>]");
    let coded = ascii85(&rows);
    assert_eq!(texts(&of(&format!("/Filter [/A85 /Fl] {both}"), coded.as_bytes()).unwrap()), ["12.5"]);
    let many = |n: usize| of(&format!("/Filter [{}]", "/AHx ".repeat(n)), b"3e").map(|_| ());
    assert_eq!(many(8), Ok(()));
    assert_eq!(many(9).unwrap_err().code(), "report.pdf_malformed");
    for wrong in ["/Predictor 2", "/Predictor 15 /Columns 0", "/Predictor 15 /Columns 99999999999 /Colors 99999999"] {
        let of = of(&format!("/Filter /FlateDecode /DecodeParms << {wrong} >>"), &flate);
        assert_eq!(of.unwrap_err().code(), "report.pdf_malformed", "{wrong}");
    }
}

fn ascii85(data: &[u8]) -> String {
    let mut out = String::new();
    for group in data.chunks(4) {
        let mut word = [0; 4];
        word[..group.len()].copy_from_slice(group);
        let mut n = u32::from_be_bytes(word);
        let mut digits = [0u8; 5];
        for d in digits.iter_mut().rev() {
            *d = (n % 85) as u8 + b'!';
            n /= 85;
        }
        out.push_str(std::str::from_utf8(&digits[..=group.len()]).unwrap());
    }
    out
}
