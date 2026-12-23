//! `RPT.MODEL.BLOCKS.CMPVIEW`: a picture that a report names by digest, on a page and in the PDF.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::parse;
use fid_report_pdf::layout::{lay_out, Item, LaidBox, Layout, Rect, Setup};
use fid_report_pdf::picture::{Pictures, NO_PICTURES};
use fid_report_pdf::text::FontSet;
use fid_report_pdf::write::write;
use fid_types::Digest;
use std::sync::Arc;

/// A PNG of one grey, whose rows are not compressed. Its checksums are zero, which this crate does not read.
fn png(width: u32, height: u32) -> Vec<u8> {
    let rows = vec![[vec![0], vec![200; width as usize * 3]].concat(); height as usize].concat();
    let mut zlib = vec![0x78, 0x01];
    let count = rows.chunks(0xffff).count();
    for (i, part) in rows.chunks(0xffff).enumerate() {
        let length = part.len() as u16;
        zlib.push(u8::from(i + 1 == count));
        zlib.extend([length.to_le_bytes(), (!length).to_le_bytes()].concat());
        zlib.extend(part);
    }
    let (a, b) =
        rows.iter().fold((1u32, 0u32), |(a, b), &r| ((a + u32::from(r)) % 65_521, (b + a + u32::from(r)) % 65_521));
    zlib.extend((b << 16 | a).to_be_bytes());
    let chunk = |kind: &[u8], data: &[u8]| [&(data.len() as u32).to_be_bytes()[..], kind, data, &[0; 4]].concat();
    let header = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 2, 0, 0, 0]].concat();
    [b"\x89PNG\r\n\x1a\n".to_vec(), chunk(b"IHDR", &header), chunk(b"IDAT", &zlib), chunk(b"IEND", b"")].concat()
}

fn digest(n: u8) -> Digest {
    Digest::from_bytes([n; 32])
}

fn block(id: &str, kind: &str, payload: &str) -> String {
    format!(r#"{{"frame":null,"id":"{id}","kind":"{kind}","payload":{payload}}}"#)
}

fn picture(id: &str, n: u8, width: u32, height: u32) -> String {
    let payload = format!(
        r#"{{"alt":"The scan 'part'.","digest":"{}","height":"{height}","key":"picture","lines":["Seen from above.","A is the largest."],"schema":"resolved_picture@1","width":"{width}"}}"#,
        digest(n)
    );
    block(id, "picture", &payload)
}

fn heading(id: &str) -> String {
    block(id, "text", r#"{"heading":true,"schema":"resolved_text@1","text":"Scan comparison"}"#)
}

fn laid(blocks: &[String], pictures: &Pictures) -> Layout {
    let report = format!(
        r#"{{"digest":"{}","pages":[{{"blocks":[{}],"id":"p"}}],"schema":"resolved_report@1","schema_version":"1"}}"#,
        digest(9),
        blocks.join(",")
    );
    lay_out(&parse(report.as_bytes()).unwrap(), &Setup::default(), &FontSet::bundled().unwrap(), pictures).unwrap()
}

fn texts(b: &LaidBox) -> Vec<String> {
    let line = |item: &Item| match item {
        Item::Line { runs, .. } => Some(runs.iter().map(|r| r.text.as_str()).collect::<String>()),
        _ => None,
    };
    b.items.iter().filter_map(line).collect()
}

fn place(layout: &Layout, id: &str) -> (usize, Rect) {
    let shown = layout.pages.iter().enumerate().flat_map(|(i, p)| p.boxes.iter().map(move |b| (i, b)));
    let of = |(i, b): (usize, &LaidBox)| {
        b.items.iter().find_map(|item| match item {
            Item::Picture { rect, .. } if b.block == id => Some((i, *rect)),
            _ => None,
        })
    };
    shown.filter_map(of).next().unwrap()
}

/// REQ-010: over the width of the page, with its lines below it, and on the same page as its heading.
#[test]
fn a_picture_is_as_wide_as_the_text_and_stays_whole() {
    let pictures = Pictures::from([(digest(1), png(140, 100).into())]);
    let blocks: Vec<String> =
        (0..3).flat_map(|i| [heading(&format!("h{i}")), picture(&format!("b{i}"), 1, 140, 100)]).collect();
    let layout = laid(&blocks, &pictures);
    // 170 mm of text on A4, so 121.428 mm high: two of them with their headings do not fit on a page.
    let places: Vec<_> = (0..3).map(|i| place(&layout, &format!("b{i}"))).collect();
    assert_eq!(places.iter().map(|(page, _)| *page).collect::<Vec<_>>(), [0, 1, 2]);
    for (_, rect) in &places {
        assert_eq!((rect.x, rect.width, rect.height), (20_000, 170_000, 121_428));
    }
    for (i, page) in layout.pages.iter().enumerate() {
        let ids: Vec<&str> = page.boxes.iter().map(|b| b.block.as_str()).collect();
        assert_eq!(ids, [format!("h{i}"), format!("b{i}")]);
        assert_eq!(texts(&page.boxes[1]), ["Seen from above.", "A is the largest."]);
    }
}

/// A picture that would be higher than the page becomes smaller, in the middle, with room for its heading.
#[test]
fn a_high_picture_is_scaled_to_the_page() {
    let pictures = Pictures::from([(digest(1), png(50, 400).into())]);
    let layout = laid(&[heading("h"), picture("b", 1, 50, 400)], &pictures);
    let (page, rect) = place(&layout, "b");
    assert_eq!((page, layout.pages.len()), (0, 1));
    assert!(rect.y + rect.height < 277_000 && rect.height > 200_000, "{rect:?}");
    assert!((rect.width * 8 - rect.height).abs() < 8);
    assert!((rect.x + rect.width / 2 - 105_000).abs() <= 1);
}

/// REQ-009: without the file, or with a file of another size, a sentence says what is missing.
#[test]
fn a_missing_file_gives_a_sentence() {
    let other = Pictures::from([(digest(1), png(140, 99).into())]);
    let broken = Pictures::from([(digest(1), Arc::from(&b"no picture"[..]))]);
    for pictures in [&NO_PICTURES, &other, &broken] {
        let layout = laid(&[picture("b", 1, 140, 100)], pictures);
        let shown = texts(&layout.pages[0].boxes[0]).join(" ");
        assert!(shown.starts_with("The picture is missing here, because its file sha256:0101"), "{shown}");
        assert!(shown.ends_with("It shows: The scan 'part'."), "{shown}");
        assert!(!layout.pages[0].boxes[0].items.iter().any(|i| matches!(i, Item::Picture { .. })));
    }
}

/// REQ-010: the file has the compressed rows of the PNG as they are, once for each picture.
#[test]
fn the_pdf_has_the_rows_of_the_png() {
    let (one, two) = (png(140, 100), png(30, 20));
    let pictures = Pictures::from([(digest(1), one.clone().into()), (digest(2), two.clone().into())]);
    let layout = laid(&[picture("a", 2, 30, 20), picture("b", 1, 140, 100), picture("c", 2, 30, 20)], &pictures);
    let file = write(&layout, &FontSet::bundled().unwrap(), &digest(9), "{}").unwrap();
    assert_eq!(file, write(&layout, &FontSet::bundled().unwrap(), &digest(9), "{}").unwrap());
    let count = |part: &[u8]| file.windows(part.len()).filter(|w| *w == part).count();
    for (png, (width, height)) in [(&one, (140, 100)), (&two, (30, 20))] {
        let rows = &png[41..png.len() - 16];
        assert_eq!(count(&[b"stream\n", rows, b"\nendstream"].concat()), 1);
        assert_eq!(count(format!("/Width {width} /Height {height} /ColorSpace /DeviceRGB").as_bytes()), 1);
    }
    assert_eq!(count(b"/Subtype /Image"), 2);
    assert_eq!((count(b"/P1 Do"), count(b"/P2 Do")), (1, 2));
    // 170 mm are 481.890 points. Without a picture the file says nothing about one.
    assert!(count(b"q\n481.890 0 0 344.205 56.693 ") == 1, "{}", String::from_utf8_lossy(&file));
    let none = write(&laid(&[heading("h")], &NO_PICTURES), &FontSet::bundled().unwrap(), &digest(9), "{}").unwrap();
    assert!(!String::from_utf8_lossy(&none).contains("XObject"));
}
