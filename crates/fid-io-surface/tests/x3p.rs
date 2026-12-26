#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::io::Write;

use common::*;
use fid_io_reg::LimitRequest;
use fid_io_surface::x3p::parse_x3p;
use fid_io_surface::{RowOrder, SurfaceData, SurfaceError, SurfaceFormat};

fn read(bytes: &[u8]) -> Result<SurfaceData, SurfaceError> {
    decode(bytes, "a.x3p")
}

/// MD5 straight from the text of RFC 1321, with the table computed from the sine.
fn md5(data: &[u8]) -> String {
    let mut m = data.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend((data.len() as u64 * 8).to_le_bytes());
    let mut s = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let r = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    for c in m.chunks(64) {
        let w: Vec<u32> = c.chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        let [mut a, mut b, mut c, mut d] = s;
        for i in 0..64usize {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((b & d) | (c & !d), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let k = (4294967296.0 * ((i + 1) as f64).sin().abs()) as u32;
            let t = a.wrapping_add(f).wrapping_add(k).wrapping_add(w[g]).rotate_left(r[i / 16][i % 4]);
            (a, d, c, b) = (d, c, b, b.wrapping_add(t));
        }
        for (x, y) in s.iter_mut().zip([a, b, c, d]) {
            *x = x.wrapping_add(y);
        }
    }
    s.iter().flat_map(|v| v.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

struct Part {
    name: &'static str,
    data: Vec<u8>,
    deflate: bool,
}

/// A ZIP archive laid out by hand after APPNOTE.TXT sections 4.3.7, 4.3.12 and 4.3.16.
fn zip(parts: &[Part]) -> Vec<u8> {
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    for p in parts {
        let packed = if p.deflate {
            let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
            e.write_all(&p.data).unwrap();
            e.finish().unwrap()
        } else {
            p.data.clone()
        };
        let mut common = Vec::new();
        for v in [20u16, 0, if p.deflate { 8 } else { 0 }, 0, 33] {
            common.extend(v.to_le_bytes());
        }
        for v in [crc32fast::hash(&p.data), packed.len() as u32, p.data.len() as u32] {
            common.extend(v.to_le_bytes());
        }
        common.extend((p.name.len() as u16).to_le_bytes());
        common.extend([0, 0]);
        let at = out.len() as u32;
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(p.name.as_bytes());
        out.extend(packed);
        dir.extend(b"PK\x01\x02\x14\x00");
        dir.extend(&common);
        dir.extend([0; 10]);
        dir.extend(at.to_le_bytes());
        dir.extend(p.name.as_bytes());
    }
    let (at, n) = (out.len() as u32, parts.len() as u16);
    out.extend(&dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

const LINK: &str = "<DataLink><PointDataLink>bindata/data.bin</PointDataLink><MD5ChecksumPointData>MD5</MD5ChecksumPointData></DataLink>";

/// `main.xml` of a 3 x 2 surface. `Increment` 0.5 and `Offset` 1 of Z are applied by the reader.
fn xml(revision: &str, kind: &str, data: &str) -> String {
    let axis = |name: &str, t: &str, d: &str, i: &str, o: &str| {
        format!("<{name}><AxisType>{t}</AxisType><DataType>{d}</DataType><Increment>{i}</Increment>{o}</{name}>")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<p:ISO5436_2 xmlns:p=\"http://www.opengps.eu/2008/ISO5436_2\">\
         <Record1><Revision>{revision}</Revision><FeatureType>SUR</FeatureType><Axes>{}{}{}</Axes></Record1>\
         <Record2><Date>2020-01-01T00:00:00</Date><Creator>Lab &amp; Co</Creator></Record2>\
         <Record3><MatrixDimension><SizeX>3</SizeX><SizeY>2</SizeY><SizeZ>1</SizeZ></MatrixDimension>{data}</Record3>\
         <Record4><ChecksumFile>md5checksum.hex</ChecksumFile></Record4></p:ISO5436_2>",
        axis("CX", "I", "D", "0.5", "<Offset>0</Offset>"),
        axis("CY", "I", "D", "2.5e-1", "<Offset/>"),
        axis("CZ", "A", kind, "0.5", "<Offset>1</Offset>"),
    )
}

const OLD: &str = "ISO5436 \u{2013} 2000";
const AMD1: &str = "ISO25178-72:2017/DAM1";

fn container(xml: &str, data: Option<&[u8]>, deflate: bool) -> Vec<u8> {
    let xml = match data {
        Some(d) => xml.replace(">MD5<", &format!(">{}<", md5(d).to_uppercase())),
        None => xml.to_string(),
    };
    let sum = format!("{} *main.xml\n", md5(xml.as_bytes()));
    let mut parts = vec![
        Part { name: "main.xml", data: xml.into_bytes(), deflate },
        Part { name: "md5checksum.hex", data: sum.into_bytes(), deflate: false },
    ];
    if let Some(d) = data {
        parts.push(Part { name: "bindata/data.bin", data: d.to_vec(), deflate });
    }
    zip(&parts)
}

/// Stored value of a height: `(z - 1) / 0.5`.
fn stored(rows: [[Option<f64>; 3]; 2]) -> Vec<f64> {
    rows.concat().into_iter().map(|z| z.map_or(f64::NAN, |z| (z - 1.0) / 0.5)).collect()
}

fn doubles(rows: [[Option<f64>; 3]; 2]) -> Vec<u8> {
    stored(rows).into_iter().flat_map(f64::to_le_bytes).collect()
}

fn good() -> Vec<u8> {
    container(&xml(AMD1, "D", LINK), Some(&doubles([BOTTOM, TOP])), true)
}

#[test]
fn amendment_1_stores_the_bottom_row_first() {
    let m = map(read(&good()).unwrap());
    assert_eq!(m.metadata["creator"].as_display().to_string(), "Lab & Co");
    check_map(m, SurfaceFormat::X3p, RowOrder::TopFirst);
    let floats: Vec<u8> = stored([BOTTOM, TOP]).into_iter().flat_map(|v| (v as f32).to_le_bytes()).collect();
    let file = container(&xml(AMD1, "F", LINK), Some(&floats), false);
    check_map(map(read(&file).unwrap()), SurfaceFormat::X3p, RowOrder::TopFirst);
}

#[test]
fn older_revisions_keep_file_order_and_say_so() {
    let file = container(&xml(OLD, "D", LINK), Some(&doubles([TOP, BOTTOM])), true);
    check_map(map(read(&file).unwrap()), SurfaceFormat::X3p, RowOrder::FileOrderUnverified);
    let list: String = stored([TOP, BOTTOM])
        .iter()
        .map(|v| if v.is_nan() { "<Datum/>".into() } else { format!("<Datum>{v:e}</Datum>") })
        .collect();
    let file = container(&xml(OLD, "D", &format!("<DataList>{list}</DataList>")), None, false);
    check_map(map(read(&file).unwrap()), SurfaceFormat::X3p, RowOrder::FileOrderUnverified);
}

#[test]
fn integers_and_profiles() {
    let long: Vec<u8> = [0i32, 2, 4, -8, 6, -14].iter().flat_map(|v| v.to_le_bytes()).collect();
    let m = map(read(&container(&xml(OLD, "L", LINK), Some(&long), true)).unwrap());
    assert_eq!(m.heights_m, [1.0, 2.0, 3.0, -3.0, 4.0, -6.0].map(Some));
    let short: Vec<u8> = [0i16, 2, -4].iter().flat_map(|v| v.to_le_bytes()).collect();
    let text = xml(OLD, "I", LINK).replace(">SUR<", ">PRF<").replace("<SizeY>2", "<SizeY>1");
    let p = profile(read(&container(&text, Some(&short), true)).unwrap());
    assert_eq!((p.dx_m, p.x_offset_m), (0.5, 0.0));
    assert_eq!(p.heights_m, [Some(1.0), Some(2.0), Some(-1.0)]);
}

#[test]
fn what_no_document_settles_is_refused() {
    let refuse = |from: &str, to: &str| {
        let text = xml(AMD1, "D", LINK);
        assert!(text.contains(from));
        reason(read(&container(&text.replace(from, to), Some(&doubles([BOTTOM, TOP])), true)))
    };
    assert_eq!(refuse(AMD1, "ISO 25178-72:2030"), "x3p_unknown_revision");
    assert_eq!(refuse(">SUR<", ">PCL<"), "x3p_point_cloud_is_not_a_map");
    assert_eq!(refuse("<AxisType>I", "<AxisType>A"), "x3p_irregular_grid");
    assert_eq!(refuse("<SizeZ>1", "<SizeZ>2"), "x3p_more_than_one_layer");
    assert_eq!(refuse("</Axes>", "<Rotation><r11>0.5</r11></Rotation></Axes>"), "x3p_rotation_not_supported");
    assert_eq!(refuse("</DataLink>", "<Other>x</Other></DataLink>"), "x3p_undocumented_validity_link");
    assert_eq!(refuse("<Increment>0.5</Increment>", ""), "x3p_missing_increment");
    assert_eq!(refuse("<Increment>0.5</Increment>", "<Increment>NaN</Increment>"), "x3p_bad_increment");
    assert_eq!(refuse("<Increment>0.5</Increment>", "<Increment>0</Increment>"), "x3p_bad_increment");
    assert_eq!(refuse("<SizeX>3</SizeX>", "<SizeX>3</SizeX><SizeX>3</SizeX>"), "x3p_duplicate_element");
    assert_eq!(refuse("<SizeX>3", "<SizeX>4294967295"), "invalid_grid_dimensions");
    assert_eq!(refuse("<SizeX>3", "<SizeX>1048576"), "x3p_wrong_number_of_points");
    assert_eq!(refuse("<SizeX>3", "<SizeX>2"), "zip_entry_too_large");
    assert_eq!(refuse("/2008/ISO5436_2\"", "/2009/other\""), "x3p_unknown_root_element");
}

#[test]
fn damaged_and_hostile_archives_are_refused() {
    let file = good();
    refuse_truncations(&file, file.len(), read);
    survive_mutations(&file, read);

    // Wrong CRC-32 in the local and the central header of `main.xml`.
    let text = xml(AMD1, "D", LINK);
    let mut parts = container(&text, Some(&doubles([BOTTOM, TOP])), false);
    let at = parts.windows(6).position(|w| w == b"<Date>").unwrap();
    parts[at + 6] = b'3';
    assert_eq!(reason(read(&parts)), "zip_crc_mismatch");

    // Valid ZIP entries whose MD5 checksums do not match.
    let mut list = vec![
        Part { name: "main.xml", data: text.clone().into_bytes(), deflate: true },
        Part { name: "md5checksum.hex", data: md5(b"other").into_bytes(), deflate: false },
        Part { name: "bindata/data.bin", data: doubles([BOTTOM, TOP]), deflate: true },
    ];
    assert_eq!(reason(read(&zip(&list))), "x3p_main_xml_checksum_mismatch");
    list[1].data = md5(text.as_bytes()).into_bytes();
    assert_eq!(reason(read(&zip(&list))), "x3p_point_data_checksum_mismatch");

    let infinite = [f64::INFINITY; 6].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    assert_eq!(reason(read(&container(&text, Some(&infinite), true))), "non_finite_height");
    let entity = text.replacen('\n', "<!DOCTYPE a [<!ENTITY b \"c\">]>", 1);
    assert_eq!(reason(read(&container(&entity, Some(&infinite), true))), "x3p_bad_xml");
}

#[test]
fn a_bomb_stops_at_the_real_output() {
    // 1 MiB of zeros in a few kilobytes, where 48 bytes are expected.
    let bomb = container(&xml(AMD1, "D", LINK), Some(&vec![0; 1_048_583]), true);
    assert!(bomb.len() < 4_000);
    let mut b = budget();
    let err = parse_x3p(&bomb, &mut b).unwrap_err();
    assert_eq!(reason(Err(err.into())), "zip_entry_too_large");
    assert!(b.alloc_used() < 100_000, "{}", b.alloc_used());

    // The same with a header that claims the 48 bytes.
    let mut liar = bomb;
    let claimed = 1_048_583u32.to_le_bytes();
    while let Some(i) = liar.windows(4).position(|w| w == claimed) {
        liar[i..i + 4].copy_from_slice(&48u32.to_le_bytes());
    }
    assert_eq!(reason(read(&liar)), "zip_entry_too_large");

    // Where a large entry is allowed, the budget stops it.
    let mut text = xml(AMD1, "D", LINK);
    text.push_str(&" ".repeat(1 << 20));
    let mut b = small(LimitRequest::default().alloc(1 << 18));
    let err = parse_x3p(&container(&text, Some(&doubles([BOTTOM, TOP])), true), &mut b).unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");
    let mut few = small(LimitRequest::default().elements(20));
    assert_eq!(parse_x3p(&good(), &mut few).unwrap_err().code(), "limit_exceeded");
}

#[test]
fn entries_that_nothing_links_are_named() {
    let text = xml(AMD1, "D", LINK);
    let data = doubles([BOTTOM, TOP]);
    let plain = map(read(&container(&text, Some(&data), true)).unwrap());
    assert!(!plain.metadata.contains_key("unverified.other_entries"));

    let text = text.replace(">MD5<", &format!(">{}<", md5(&data)));
    let parts = |name| {
        [
            Part { name: "main.xml", data: text.clone().into_bytes(), deflate: true },
            Part { name: "md5checksum.hex", data: md5(text.as_bytes()).into_bytes(), deflate: false },
            Part { name: "bindata/", data: vec![], deflate: false },
            Part { name: "bindata/data.bin", data: data.clone(), deflate: true },
            Part { name, data: vec![0b0011_1101], deflate: false },
        ]
    };
    let m = map(read(&zip(&parts("bindata/mask.bin"))).unwrap());
    assert!(m.metadata["unverified.other_entries"].as_display().to_string().starts_with("1 "));
    assert_eq!(reason(read(&zip(&parts("bindata/valid.bin")))), "x3p_undocumented_validity_link");
}

#[test]
fn an_offset_the_file_leaves_out_is_named() {
    let text = xml(AMD1, "D", LINK);
    let m = |text: &str| map(read(&container(text, Some(&doubles([BOTTOM, TOP])), true)).unwrap());
    // `CY` has an empty `Offset`.
    assert!(m(&text).metadata.contains_key("unverified.offset"));
    assert!(!m(&text.replace("<Offset/>", "<Offset>0</Offset>")).metadata.contains_key("unverified.offset"));
}
