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
    // A map that cannot be read leaves the encoding.
    for broken in [stream("/Filter /LZWDecode", b"x"), stream("", b"1 beginbfrange <31> <32>"), b"(text)".to_vec()] {
        assert_eq!(texts(&one_font(&font, "<31 32> Tj", &[broken])), ["12"]);
    }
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
    // The standard fonts come without widths: Adobe's published ones.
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
    // A gap of a quarter em is a space; a whole em, or a step back, begins another text.
    assert_eq!(starts("[(1) -249 (2)] TJ"), at(&[("12", 500)]));
    assert_eq!(starts("[(1) -250 (2)] TJ"), at(&[("1 2", 500)]));
    assert_eq!(starts("[(1) -200 -50 (2)] TJ"), at(&[("1 2", 500)]));
    assert_eq!(starts("[(1 ) -500 (2)] TJ"), at(&[("1 2", 500)]));
    assert_eq!(starts("[(1) -1000 (2)] TJ"), at(&[("1", 500), ("2", 630)]));
    assert_eq!(starts("[(2) 2000 (1)] TJ"), at(&[("1", 400), ("2", 500)]));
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
    let got = extract(&page("", content, &[])).unwrap();
    assert_eq!(texts(&got), ["A", "B"]);
    assert_eq!(got.map.page_kind, PageKind::Mixed);
    // The data ends at EI as a word of its own.
    let content = "BT /F 10 Tf BI /W 4 /H 4 ID \u{1} EIx (X) Tj\nEI (B) Tj ET";
    assert_eq!(texts(&extract(&page("", content, &[])).unwrap()), ["B"]);
    let got = extract(&page("", "BI /W 4 /H 4 ID \u{1}\u{2}", &[])).unwrap();
    assert_eq!(got.map.page_kind, PageKind::RasterOnly);
}

#[test]
fn a_curve_ends_where_the_next_line_begins() {
    let got = extract(&page("", "10 10 m 20 10 20 20 30 30 c 60 30 l 70 40 80 50 v 80 90 l S", &[])).unwrap();
    let ends: Vec<[i64; 4]> =
        got.segments.iter().map(|s| [s.x0, s.y0, s.x1, s.y1].map(|c| (c * 72 + 1270) / 2540)).collect();
    assert_eq!(ends, [[30, 270, 60, 270], [80, 250, 80, 210]]);
    assert_eq!(got.map.frame_boxes.len(), 1);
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
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R >>".to_vec(),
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
