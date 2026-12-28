#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_io_plugin::abi::{negotiate_version, PluginDescriptor, HOST_CONTRACT_VERSION};
use fid_io_reg::{
    Budget, DetectError, Direction, FormatDescriptor, FormatId, LimitRequest, Matcher, Origin, OriginFilter, Phase,
    Principal, Registry, Signature, VersionRange, DETECT_PREFIX_LEN,
};
use fid_io_surface::{
    decode_surface, plugin_spec_for_format, register_surface_formats, sniff_vendor_surface_container, SurfaceData,
    SurfaceFormat as F,
};

const ALL_VENDOR_FORMATS: [F; 11] = [
    F::DigitalSurfSur,
    F::AliconaAl3d,
    F::KeyenceVk,
    F::SensofarPlu,
    F::ZygoDatx,
    F::WykoOpd,
    F::TaylorHobsonPrf,
    F::S3d,
    F::OlympusOls,
    F::ParkPsiaTiff,
    F::OpticalVendorOther,
];

const ALL_FIRST_PARTY_FORMATS: [F; 12] = [
    F::SdfAscii,
    F::SdfBinary,
    F::X3p,
    F::Bcr,
    F::Bcrf,
    F::GwyddionGwy,
    F::ZygoDat,
    F::ZygoAscii,
    F::ZygoXyz,
    F::Smd,
    F::WykoAscii,
    F::NanoScope,
];

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    for &(name, data) in entries {
        let mut common = Vec::new();
        for v in [20u16, 0, 0, 0, 33] {
            common.extend(v.to_le_bytes());
        }
        for v in [crc32fast::hash(data), data.len() as u32, data.len() as u32] {
            common.extend(v.to_le_bytes());
        }
        common.extend((name.len() as u16).to_le_bytes());
        common.extend([0u8, 0]);
        let at = out.len() as u32;
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(data);
        dir.extend(b"PK\x01\x02\x14\x00");
        dir.extend(&common);
        dir.extend([0u8; 10]);
        dir.extend(at.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let (at, n) = (out.len() as u32, entries.len() as u16);
    out.extend(&dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0u8, 0]);
    out
}

/// Builds a streaming ZIP32 archive using general-purpose bit 3 (`flags = 0x0008`, `comp_size = 0`
/// in local headers followed by a 16-byte `PK\x07\x08` data descriptor).
fn build_streaming_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    for &(name, data) in entries {
        let crc = crc32fast::hash(data);
        let len = data.len() as u32;
        let at = out.len() as u32;
        out.extend(b"PK\x03\x04");
        for v in [20u16, 0x0008, 0, 0, 33] {
            out.extend(v.to_le_bytes());
        }
        for v in [0u32, 0u32, 0u32] {
            out.extend(v.to_le_bytes());
        }
        out.extend((name.len() as u16).to_le_bytes());
        out.extend([0u8, 0]);
        out.extend(name.as_bytes());
        out.extend(data);
        // 16-byte PK\x07\x08 data descriptor.
        out.extend(b"PK\x07\x08");
        out.extend(crc.to_le_bytes());
        out.extend(len.to_le_bytes());
        out.extend(len.to_le_bytes());

        dir.extend(b"PK\x01\x02\x14\x00");
        for v in [20u16, 0x0008, 0, 0, 33] {
            dir.extend(v.to_le_bytes());
        }
        for v in [crc, len, len] {
            dir.extend(v.to_le_bytes());
        }
        dir.extend((name.len() as u16).to_le_bytes());
        dir.extend([0u8, 0]);
        dir.extend([0u8; 10]);
        dir.extend(at.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let (at, n) = (out.len() as u32, entries.len() as u16);
    out.extend(&dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0u8, 0]);
    out
}

fn minimal_psia_tiff_prefix(big_endian: bool, next_ifd: u32) -> Vec<u8> {
    let mut out = Vec::new();
    if big_endian {
        out.extend(b"MM\x00\x2A");
        out.extend(8u32.to_be_bytes());
        out.extend(1u16.to_be_bytes());
        out.extend([0xC5, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x01, 0x0E, 0x03, 0x13, 0x01]);
        out.extend(next_ifd.to_be_bytes());
    } else {
        out.extend(b"II\x2A\x00");
        out.extend(8u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend([0x00, 0xC5, 0x04, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x13, 0x03, 0x0E]);
        out.extend(next_ifd.to_le_bytes());
    }
    out
}

#[test]
fn register_surface_formats_is_atomic_and_detects_all_first_party_formats() {
    let mut reg = Registry::new();
    let descs = register_surface_formats(&mut reg).unwrap();
    assert_eq!(descs.len(), 13);
    assert_eq!(reg.list(Direction::Import, OriginFilter::FirstParty).len(), 12);
    assert_eq!(reg.list(Direction::Export, OriginFilter::FirstParty).len(), 1);

    // Duplicate registration fails atomically without mutating `reg`.
    let before_len = reg.len();
    let err = register_surface_formats(&mut reg).unwrap_err();
    assert!(matches!(err, DetectError::Duplicate { .. }));
    assert_eq!(reg.len(), before_len);

    // Partial duplicate on the 13th descriptor leaves registry completely untouched!
    let mut partial = Registry::new();
    let pre = FormatDescriptor::new(
        FormatId::new("surface.nanoscope.spm").unwrap(),
        VersionRange::new("1", "1").unwrap(),
        vec![],
        vec!["spm".to_string()],
        CValue::Obj(BTreeMap::new()),
        Phase::new(3).unwrap(),
        Origin::FirstParty,
        Direction::Import,
    )
    .unwrap();
    partial.register(pre).unwrap();
    assert_eq!(partial.len(), 1);
    assert!(matches!(register_surface_formats(&mut partial), Err(DetectError::Duplicate { .. })));
    assert_eq!(partial.len(), 1, "registry must remain unchanged on duplicate error");

    // Verify all 11 magic-bearing first-party import formats are detected cleanly via Registry::detect.
    let cases: &[(&[u8], Option<&str>, &str)] = &[
        (b"aISO-1.0\r\n", Some("a.sdf"), "surface.sdf.ascii"),
        (b"aBCR-1.0\n", Some("a.sdf"), "surface.sdf.ascii"),
        (b"aB46-1.0\n", Some("a.sdf"), "surface.sdf.ascii"),
        (b"bISO-1.0", Some("a.sdf"), "surface.sdf.binary"),
        (b"bBCR-1.0", Some("a.sdf"), "surface.sdf.binary"),
        (b"fileformat = bcrstm\n", Some("a.bcr"), "surface.bcr"),
        (b"\xFF\xFEf\0i\0l\0e\0f\0o\0r\0m\0a\0t\0=\0b\0c\0r\0s\0t\0m\0\n\0", Some("a.bcr"), "surface.bcr"),
        (b"fileformat = bcrf\n", Some("a.bcr"), "surface.bcrf"),
        (b"fileformat = bcrf\n", Some("a.bcrf"), "surface.bcrf"),
        (b"\xFF\xFEf\0i\0l\0e\0f\0o\0r\0m\0a\0t\0=\0b\0c\0r\0f\0\n\0", Some("a.bcrf"), "surface.bcrf"),
        (b"GWYP\0\0\0\0", Some("a.gwy"), "surface.gwy"),
        (b"\x88\x1B\x03\x6F\0\x01", Some("a.dat"), "surface.zygo.dat"),
        (b"\x88\x1B\x03\x70\0\x02", Some("a.dat"), "surface.zygo.dat"),
        (b"\x88\x1B\x03\x71\0\x03", Some("a.dat"), "surface.zygo.dat"),
        (b"Zygo ASCII Data File - Format 2\n", Some("a.txt"), "surface.zygo.ascii"),
        (b"Zygo XYZ Data File - Format 1\n", Some("a.xyz"), "surface.zygo.xyz"),
        (b"ISO 5436 - 2000\0", Some("a.smd"), "surface.smd"),
        (b"Wyko ASCII Data File Format 2\t0\t1\n", Some("a.asc"), "surface.wyko.ascii"),
        (b"\\*File list\r\n", Some("a.000"), "surface.nanoscope.spm"),
        (b"\\*File list\r\n", Some("a.spm"), "surface.nanoscope.spm"),
    ];
    for &(prefix, fname, expected_id) in cases {
        let got = reg.detect(prefix, prefix.len() as u64, fname, None).unwrap();
        assert_eq!(got.as_str(), expected_id, "failed on {fname:?}");
    }

    // X3P uses empty signatures (mesh-3mf precedent) and resolves via named format ID.
    let x3p_id = FormatId::new("surface.x3p").unwrap();
    assert_eq!(reg.get(&x3p_id, Direction::Import).unwrap().signatures(), &[]);
    assert_eq!(reg.detect(b"PK\x03\x04", 4, Some("part.x3p"), Some(&x3p_id)).unwrap(), x3p_id);

    // Plain ZIP, unanchored "main.xml" text, and plain TIFF are NEVER falsely claimed!
    assert_eq!(reg.detect(b"PK\x03\x04\x14\x00\x00\x00", 8, Some("a.zip"), None).unwrap_err(), DetectError::Unknown);
    let fake_text = b"012345678901234567890123456789main.xml";
    assert_eq!(
        reg.detect(fake_text, fake_text.len() as u64, Some("notes.md"), None).unwrap_err(),
        DetectError::Unknown
    );
    assert_eq!(
        reg.detect(b"II\x2A\x00\x08\x00\x00\x00", 8, Some("plain.tiff"), None).unwrap_err(),
        DetectError::Unknown
    );
}

#[test]
fn combined_registry_coexistence_and_zero_container_poisoning() {
    let mut reg = Registry::new();

    // 1. Register all 13 first-party surface descriptors.
    register_surface_formats(&mut reg).unwrap();

    // 2. Register all 11 vendor surface plugin descriptors at ABI 1.0 (Origin::Plugin), including ParkPsiaTiff.
    let forbidden_magics: [&[u8]; 4] = [b"PK\x03\x04", b"\x89HDF\r\n\x1A\n", b"II\x2A\x00", b"MM\x00\x2A"];
    for fmt in ALL_VENDOR_FORMATS {
        let spec = plugin_spec_for_format(fmt).unwrap();
        let desc = spec.build_plugin_descriptor("1.0.0", 64 * 1024 * 1024, 5_000).unwrap();
        desc.validate().unwrap();
        negotiate_version(HOST_CONTRACT_VERSION, desc.contract).unwrap();

        // JSON canonical round-trip check.
        let json = desc.to_canonical_json().unwrap();
        assert_eq!(PluginDescriptor::from_json(&json).unwrap(), desc);

        // ZERO ZIP/HDF5/TIFF signature poisoning across ALL vendor plugin descriptors!
        for fspec in &desc.formats {
            for sig in &fspec.signatures {
                for bad in forbidden_magics {
                    assert_ne!(sig.bytes.as_slice(), bad, "poisoning signature {bad:?} in {}", fspec.format_id);
                }
            }
        }
        spec.register_plugin(&mut reg, "1.0.0", 64 * 1024 * 1024, 5_000).unwrap();
    }

    // Verify ParkPsiaTiff plugin spec has empty descriptor_signatures (zero TIFF magic poisoning).
    let psia_spec = plugin_spec_for_format(F::ParkPsiaTiff).unwrap();
    assert_eq!(psia_spec.format_id, "surface.park.psia.tiff");
    assert_eq!(psia_spec.plugin_id, "fid.plugin.park.psia.tiff");
    assert!(psia_spec.descriptor_signatures.is_empty());
    assert_eq!(psia_spec.extensions, &["tif", "tiff"]);

    // Specifically verify TaylorHobsonPrf hyphenated FormatId & ReaderId (no underscore).
    let th = plugin_spec_for_format(F::TaylorHobsonPrf).unwrap();
    assert_eq!(th.format_id, "surface.taylor-hobson.prf");
    assert_eq!(th.plugin_id, "fid.plugin.taylor-hobson.prf");
    assert!(th.descriptor_signatures.is_empty());

    // All 12 first-party decoded formats return None from plugin_spec_for_format.
    for fmt in ALL_FIRST_PARTY_FORMATS {
        assert_eq!(plugin_spec_for_format(fmt), None, "{fmt:?} must not have a plugin spec");
    }

    // 3. Verify in surface+plugin registry (before adding xlsx-workbook) that generic/open ZIPs
    //    NEVER collide or get hijacked by KeyenceVk or SensofarPlu!
    let x3p_zip = build_stored_zip(&[("main.xml", b"<x/>"), ("md5checksum.hex", b"abc")]);
    let tmf_zip = build_stored_zip(&[("[Content_Types].xml", b"<t/>"), ("3D/3dmodel.model", b"<m/>")]);
    let fidpkg_zip = build_stored_zip(&[("manifest.json", b"{}")]);
    let generic_zip = build_stored_zip(&[("readme.txt", b"hello")]);
    for (label, bytes, fname) in [
        ("x3p", x3p_zip.as_slice(), Some("part.x3p")),
        ("3mf", tmf_zip.as_slice(), Some("part.3mf")),
        ("fidpkg", fidpkg_zip.as_slice(), Some("pkg.fidpkg")),
        ("generic", generic_zip.as_slice(), Some("archive.zip")),
    ] {
        assert_eq!(
            reg.detect(bytes, bytes.len() as u64, fname, None).unwrap_err(),
            DetectError::Unknown,
            "{label} ZIP was poisoned in surface+plugin registry!"
        );
    }

    // 4. Add synthetic sibling workspace descriptors: ct-tiff-stack (prio 80), mesh-3mf (empty), xlsx-workbook (prio 1).
    let empty_schema = CValue::Obj(BTreeMap::new());
    reg.register(
        FormatDescriptor::new(
            FormatId::new("ct-tiff-stack").unwrap(),
            VersionRange::new("6.0", "6.0").unwrap(),
            vec![
                Signature::new(0, Matcher::Bytes(b"II\x2A\x00".to_vec()), 80).unwrap(),
                Signature::new(0, Matcher::Bytes(b"MM\x00\x2A".to_vec()), 80).unwrap(),
            ],
            vec!["tif".to_string(), "tiff".to_string()],
            empty_schema.clone(),
            Phase::new(2).unwrap(),
            Origin::FirstParty,
            Direction::Import,
        )
        .unwrap(),
    )
    .unwrap();
    reg.register(
        FormatDescriptor::new(
            FormatId::new("mesh-3mf").unwrap(),
            VersionRange::new("1.2", "1.3").unwrap(),
            vec![],
            vec!["3mf".to_string()],
            empty_schema.clone(),
            Phase::new(1).unwrap(),
            Origin::FirstParty,
            Direction::Import,
        )
        .unwrap(),
    )
    .unwrap();
    reg.register(
        FormatDescriptor::new(
            FormatId::new("xlsx-workbook").unwrap(),
            VersionRange::new("2007", "*").unwrap(),
            vec![Signature::new(0, Matcher::Bytes(b"PK\x03\x04".to_vec()), 1).unwrap()],
            vec!["xlsm".to_string(), "xlsx".to_string()],
            empty_schema,
            Phase::new(1).unwrap(),
            Origin::FirstParty,
            Direction::Import,
        )
        .unwrap(),
    )
    .unwrap();

    // Plain TIFF resolves cleanly to ct-tiff-stack (prio 80) with ZERO collision against plugin ParkPsiaTiff!
    assert_eq!(
        reg.detect(b"II\x2A\x00\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00", 14, Some("ct.tiff"), None).unwrap().as_str(),
        "ct-tiff-stack"
    );
    assert_eq!(
        reg.detect(b"MM\x00\x2A\x00\x00\x00\x08\x00\x00\x00\x00\x00\x00", 14, Some("ct.tif"), None).unwrap().as_str(),
        "ct-tiff-stack"
    );
    // Named dispatch to plugin `surface.park.psia.tiff` resolves cleanly to Origin::Plugin!
    let psia_id = FormatId::new("surface.park.psia.tiff").unwrap();
    let psia_le = minimal_psia_tiff_prefix(false, 0);
    assert_eq!(reg.detect(&psia_le, psia_le.len() as u64, Some("afm.tiff"), Some(&psia_id)).unwrap(), psia_id);
    assert_eq!(reg.get(&psia_id, Direction::Import).unwrap().origin(), Origin::Plugin);

    // XLSX still resolves cleanly to xlsx-workbook at priority 1 (no plugin hijacking!).
    let xlsx_zip = build_stored_zip(&[("[Content_Types].xml", b"<x/>"), ("xl/workbook.xml", b"<w/>")]);
    assert_eq!(
        reg.detect(&xlsx_zip, xlsx_zip.len() as u64, Some("report.xlsx"), None).unwrap().as_str(),
        "xlsx-workbook"
    );

    // Unambiguous non-container vendor magics resolve cleanly via Origin::Plugin descriptors!
    for (magic, fname, exp) in [
        (b"DIGITAL SURF\0".as_slice(), Some("a.sur"), "surface.sur"),
        (b"DSCOMPRESSED\0".as_slice(), Some("a.sur"), "surface.sur"),
        (b"AliconaImaging\0".as_slice(), Some("a.al3d"), "surface.alicona.al3d"),
        (b"VK4_data".as_slice(), Some("a.vk4"), "surface.keyence.vk"),
        (b"VK6_data".as_slice(), Some("a.vk6"), "surface.keyence.vk"),
        (b"VK7_data".as_slice(), Some("a.vk7"), "surface.keyence.vk"),
    ] {
        let id = reg.detect(magic, magic.len() as u64, fname, None).unwrap();
        assert_eq!(id.as_str(), exp);
        assert_eq!(reg.get(&id, Direction::Import).unwrap().origin(), Origin::Plugin);
    }
}

#[test]
fn sniff_vendor_surface_container_blocks_open_and_misnamed_zips_plain_tiff_and_generic_hdf5() {
    // 1. All 12 first-party decoded formats return None.
    for (prefix, fname) in [
        (b"aISO-1.0\n".as_slice(), Some("a.sdf")),
        (b"bISO-1.0".as_slice(), Some("a.sdf")),
        (b"fileformat = bcrstm\n".as_slice(), Some("a.bcr")),
        (b"fileformat = bcrf\n".as_slice(), Some("a.bcrf")),
        (b"GWYP".as_slice(), Some("a.gwy")),
        (b"\x88\x1B\x03\x70".as_slice(), Some("a.dat")),
        (b"Zygo ASCII Data File".as_slice(), Some("a.asc")),
        (b"Zygo XYZ Data File".as_slice(), Some("a.xyz")),
        (b"ISO 5436".as_slice(), Some("a.smd")),
        (b"Wyko ASCII Data File".as_slice(), Some("a.asc")),
        (b"\\*File list".as_slice(), Some("a.spm")),
        (b"PK\x03\x04", Some("part.x3p")),
    ] {
        assert_eq!(sniff_vendor_surface_container(prefix, fname), None, "first-party {fname:?} must return None");
    }

    // 2. TIFF container guard: valid acyclic LE & BE PSIA TIFFs route to ParkPsiaTiff plugin spec
    //    with empty descriptor_signatures; plain non-PSIA TIFFs (even misnamed .opd/.nms) and
    //    cyclic PSIA TIFFs MUST return None!
    for big_endian in [false, true] {
        let psia_ok = minimal_psia_tiff_prefix(big_endian, 0);
        for fname in [None, Some("afm.tiff"), Some("afm.tif")] {
            let sniffed = sniff_vendor_surface_container(&psia_ok, fname).unwrap();
            assert_eq!(sniffed.format, F::ParkPsiaTiff);
            assert_eq!(sniffed.format_id, "surface.park.psia.tiff");
            assert!(sniffed.descriptor_signatures.is_empty());
        }
        let psia_cyclic = minimal_psia_tiff_prefix(big_endian, 8);
        assert_eq!(sniff_vendor_surface_container(&psia_cyclic, Some("cyclic.tiff")), None);
        assert_eq!(sniff_vendor_surface_container(&psia_cyclic, None), None);
    }
    for plain in [b"II\x2A\x00\x08\x00\x00\x00".as_slice(), b"MM\x00\x2A\x00\x00\x00\x08".as_slice()] {
        for fname in [None, Some("plain.tiff"), Some("plain.tif"), Some("misnamed.opd"), Some("misnamed.nms")] {
            assert_eq!(sniff_vendor_surface_container(plain, fname), None);
        }
    }

    // 3. Generic HDF5 returns None; `.datx` returns ZygoDatx with empty descriptor_signatures.
    assert_eq!(sniff_vendor_surface_container(b"\x89HDF\r\n\x1A\n", None), None);
    assert_eq!(sniff_vendor_surface_container(b"\x89HDF\r\n\x1A\n", Some("generic.h5")), None);
    let datx = sniff_vendor_surface_container(b"\x89HDF\r\n\x1A\n", Some("scan.datx")).unwrap();
    assert_eq!(datx.format, F::ZygoDatx);
    assert!(datx.descriptor_signatures.is_empty());

    // 4. Protected open ZIPs MUST return None EVEN IF misnamed `.plux`, `.vk6`, or `.vk7`!
    //    Test 1st entry (truncated), 2nd entry (full ZIP CD), AND > 64 KiB DETECT_PREFIX_LEN prefixes
    //    (Challenger 2 BUG-2 regressions)!
    let protected_first_zips = [
        build_stored_zip(&[("main.xml", b"<x/>")]),
        build_stored_zip(&[("md5checksum.hex", b"00")]),
        build_stored_zip(&[("[Content_Types].xml", b"<c/>")]),
        build_stored_zip(&[("_rels/.rels", b"<r/>")]),
        build_stored_zip(&[("manifest.json", b"{}")]),
    ];
    let protected_second_zips = [
        build_stored_zip(&[("other.bin", b"123"), ("main.xml", b"<x/>")]),
        build_stored_zip(&[("other.bin", b"123"), ("[Content_Types].xml", b"<c/>")]),
        build_stored_zip(&[("other.bin", b"123"), ("manifest.json", b"{}")]),
    ];
    for zip_bytes in &protected_first_zips {
        let trunc = &zip_bytes[..zip_bytes.len().min(64)];
        for evil_name in [Some("evil.plux"), Some("evil.vk6"), Some("evil.vk7"), Some("a.zip"), None] {
            assert_eq!(sniff_vendor_surface_container(trunc, evil_name), None);
            assert_eq!(sniff_vendor_surface_container(zip_bytes, evil_name), None);
        }
    }
    for zip_bytes in &protected_second_zips {
        for evil_name in [Some("evil.plux"), Some("evil.vk6"), Some("evil.vk7")] {
            assert_eq!(sniff_vendor_surface_container(zip_bytes, evil_name), None);
        }
    }

    // 4b. Challenger 2 BUG-2 Regressions (> 64 KiB ZIPs sliced to DETECT_PREFIX_LEN = 65,536 B):
    let big_blob = vec![0x42u8; 70 * 1024];

    // (a) > 64 KiB .x3p prefix: entry #1 bindata/z.bin (32 B), entry #2 main.xml @ offset 75, entry #3 70 KiB.
    let big_x3p = build_stored_zip(&[
        ("bindata/z.bin", &[0u8; 32]),
        ("main.xml", b"<ISO5436_2/>"),
        ("bindata/extra.bin", &big_blob),
    ]);
    assert!(big_x3p.len() > DETECT_PREFIX_LEN);
    let big_x3p_prefix = &big_x3p[..DETECT_PREFIX_LEN];
    for evil in [Some("evil.plux"), Some("evil.vk6"), Some("evil.vk7")] {
        assert_eq!(sniff_vendor_surface_container(big_x3p_prefix, evil), None, "hijacked >64KiB .x3p as {evil:?}");
    }

    // (b) > 64 KiB .3mf/.xlsx/.docx OPC prefix: entry #1 3D/ (0 B), entry #2 [Content_Types].xml @ offset 33, entry #3 70 KiB.
    let big_opc =
        build_stored_zip(&[("3D/", &[]), ("[Content_Types].xml", b"<Types/>"), ("3D/3dmodel.model", &big_blob)]);
    assert!(big_opc.len() > DETECT_PREFIX_LEN);
    let big_opc_prefix = &big_opc[..DETECT_PREFIX_LEN];
    for evil in [Some("renamed.plux"), Some("renamed.vk6"), Some("renamed.vk7")] {
        assert_eq!(sniff_vendor_surface_container(big_opc_prefix, evil), None, "hijacked >64KiB OPC as {evil:?}");
    }

    // (c) > 64 KiB streaming data-descriptor (flags = 0x0008, comp_size = 0 + PK\x07\x08) .x3p prefix.
    let big_stream_x3p = build_streaming_zip(&[
        ("bindata/z.bin", &[0x11u8; 32]),
        ("main.xml", b"<ISO5436_2/>"),
        ("bindata/extra.bin", &big_blob),
    ]);
    assert!(big_stream_x3p.len() > DETECT_PREFIX_LEN);
    let big_stream_prefix = &big_stream_x3p[..DETECT_PREFIX_LEN];
    for evil in [Some("stream.plux"), Some("stream.vk6"), Some("stream.vk7")] {
        assert_eq!(
            sniff_vendor_surface_container(big_stream_prefix, evil),
            None,
            "hijacked >64KiB streaming .x3p as {evil:?}"
        );
    }

    // (d) > 64 KiB genuine vendor ZIP prefix STILL matches SensofarPlu / KeyenceVk cleanly!
    let big_vendor = build_stored_zip(&[("vendor_meta.bin", &[0xAAu8; 32]), ("vendor_height.bin", &big_blob)]);
    assert!(big_vendor.len() > DETECT_PREFIX_LEN);
    let big_vendor_prefix = &big_vendor[..DETECT_PREFIX_LEN];
    assert_eq!(sniff_vendor_surface_container(big_vendor_prefix, Some("scan.plux")).unwrap().format, F::SensofarPlu);
    assert_eq!(sniff_vendor_surface_container(big_vendor_prefix, Some("scan.vk6")).unwrap().format, F::KeyenceVk);
    assert_eq!(sniff_vendor_surface_container(big_vendor_prefix, Some("scan.vk7")).unwrap().format, F::KeyenceVk);

    // 5. Genuine non-protected vendor ZIPs named `.plux` / `.vk6` / `.vk7` match cleanly with zero PK\x03\x04 signatures.
    let vendor_zip = build_stored_zip(&[("vendor_height.bin", b"\x01\x02\x03\x04")]);
    assert_eq!(sniff_vendor_surface_container(&vendor_zip, None), None);
    assert_eq!(sniff_vendor_surface_container(&vendor_zip, Some("archive.zip")), None);
    let plux = sniff_vendor_surface_container(&vendor_zip, Some("scan.plux")).unwrap();
    assert_eq!(plux.format, F::SensofarPlu);
    assert!(plux.descriptor_signatures.is_empty());
    let vk6 = sniff_vendor_surface_container(&vendor_zip, Some("scan.vk6")).unwrap();
    assert_eq!(vk6.format, F::KeyenceVk);
    assert!(!vk6.descriptor_signatures.iter().any(|&(_, b)| b == b"PK\x03\x04"));

    // 6. Truncated/hostile PK\x03\x04 local-header loop fuzz (flags = 0x0008 + repeated PK\x03\x04,
    //    comp_size = u32::MAX, name_len = u16::MAX, extra_len = u16::MAX, zero-length cycles) -> 0 panics, 0 hangs!
    let hostile_zip = b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xFF\xFF\x00\x00short";
    for len in 4..=hostile_zip.len() {
        let _ = sniff_vendor_surface_container(&hostile_zip[..len], Some("a.plux"));
    }
    let mut repeated_stream = Vec::new();
    for _ in 0..400 {
        let mut hdr = [0u8; 30];
        hdr[0..4].copy_from_slice(b"PK\x03\x04");
        hdr[6..8].copy_from_slice(&0x0008u16.to_le_bytes()); // streaming bit 3
        hdr[18..22].copy_from_slice(&u32::MAX.to_le_bytes()); // ZIP64 sentinel
        repeated_stream.extend(hdr);
    }
    let _ = sniff_vendor_surface_container(&repeated_stream, Some("a.plux"));

    let mut max_fields = [0u8; 64];
    max_fields[0..4].copy_from_slice(b"PK\x03\x04");
    max_fields[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
    max_fields[26..28].copy_from_slice(&u16::MAX.to_le_bytes());
    max_fields[28..30].copy_from_slice(&u16::MAX.to_le_bytes());
    let _ = sniff_vendor_surface_container(&max_fields, Some("a.vk6"));

    // 7. Closed/NDA `.nms` and extension-only undocumented vendor formats return valid specs.
    let nms = sniff_vendor_surface_container(b"\x00\x01\x02", Some("scan.nms")).unwrap();
    assert_eq!(nms.format, F::OpticalVendorOther);
    assert!(nms.descriptor_signatures.is_empty());
    let prf = sniff_vendor_surface_container(b"\x00\x01\x02", Some("trace.prf")).unwrap();
    assert_eq!(prf.format, F::TaylorHobsonPrf);
    assert_eq!(prf.format_id, "surface.taylor-hobson.prf");
}

/// RFC 1321 MD5 helper for building valid `decode_surface`-decodable ISO 25178-72 `.x3p` test archives.
fn md5_hex(data: &[u8]) -> String {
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

fn build_valid_x3p_xml(nx: usize, ny: usize, data_md5: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <p:ISO5436_2 xmlns:p=\"http://www.opengps.eu/2008/ISO5436_2\">\
         <Record1><Revision>ISO25178-72:2017/DAM1</Revision><FeatureType>SUR</FeatureType><Axes>\
         <CX><AxisType>I</AxisType><DataType>D</DataType><Increment>1e-6</Increment><Offset>0</Offset></CX>\
         <CY><AxisType>I</AxisType><DataType>D</DataType><Increment>1e-6</Increment><Offset>0</Offset></CY>\
         <CZ><AxisType>A</AxisType><DataType>I</DataType><Increment>1e-9</Increment><Offset>0</Offset></CZ>\
         </Axes></Record1>\
         <Record2><Date>2026-01-01T00:00:00</Date></Record2>\
         <Record3><MatrixDimension><SizeX>{nx}</SizeX><SizeY>{ny}</SizeY><SizeZ>1</SizeZ></MatrixDimension>\
         <DataLink><PointDataLink>bindata/data.bin</PointDataLink>\
         <MD5ChecksumPointData>{data_md5}</MD5ChecksumPointData></DataLink></Record3>\
         <Record4><ChecksumFile>md5checksum.hex</ChecksumFile></Record4></p:ISO5436_2>"
    )
}

/// Builds a ZIP64-marked archive (`comp_size = u32::MAX`, `uncomp_size = u32::MAX` plus ZIP64
/// extended information extra field `0x0001` in each local header).
fn build_zip64_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for &(name, data) in entries {
        let crc = crc32fast::hash(data);
        let len64 = data.len() as u64;
        let mut extra = Vec::new();
        extra.extend(0x0001u16.to_le_bytes());
        extra.extend(16u16.to_le_bytes());
        extra.extend(len64.to_le_bytes());
        extra.extend(len64.to_le_bytes());

        out.extend(b"PK\x03\x04");
        for v in [45u16, 0, 0, 0, 33] {
            out.extend(v.to_le_bytes());
        }
        out.extend(crc.to_le_bytes());
        out.extend(u32::MAX.to_le_bytes());
        out.extend(u32::MAX.to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend((extra.len() as u16).to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(&extra);
        out.extend(data);
    }
    out
}

/// Builds a valid ZIP32 archive (`flags = 0`) where entry 0's local header `comp_size` is
/// overridden with `entry0_local_comp_size` while the central directory retains exact sizes.
fn build_stored_zip_with_local_comp_override(entries: &[(&str, &[u8])], entry0_local_comp_size: u32) -> Vec<u8> {
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    for (idx, &(name, data)) in entries.iter().enumerate() {
        let crc = crc32fast::hash(data);
        let exact_len = data.len() as u32;
        let local_comp = if idx == 0 { entry0_local_comp_size } else { exact_len };
        let at = out.len() as u32;

        out.extend(b"PK\x03\x04");
        for v in [20u16, 0, 0, 0, 33] {
            out.extend(v.to_le_bytes());
        }
        for v in [crc, local_comp, exact_len] {
            out.extend(v.to_le_bytes());
        }
        out.extend((name.len() as u16).to_le_bytes());
        out.extend([0u8, 0]);
        out.extend(name.as_bytes());
        out.extend(data);

        dir.extend(b"PK\x01\x02\x14\x00");
        for v in [20u16, 0, 0, 0, 33] {
            dir.extend(v.to_le_bytes());
        }
        for v in [crc, exact_len, exact_len] {
            dir.extend(v.to_le_bytes());
        }
        dir.extend((name.len() as u16).to_le_bytes());
        dir.extend([0u8, 0]);
        dir.extend([0u8; 10]);
        dir.extend(at.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let (at, n) = (out.len() as u32, entries.len() as u16);
    out.extend(&dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0u8, 0]);
    out
}

#[test]
fn w2_bug_1_false_pk_magic_in_streaming_and_zip64_x3p_never_hijacked() {
    let big_blob = vec![0x42u8; 70 * 1024];

    // 1. Exact Challenger 2 W2-BUG-1 repros (Variant A: PK\x03\x04 + 0x00s; Variant B: PK\x03\x04 + 0xFFs)
    //    plus repeated-magic repro (300 copies of PK\x03\x04 in entry #1):
    //    ALL are 100% valid decode_surface-decodable > 64 KiB streaming .x3p archives!
    let mut grid_zeros = [0x00u8; 32];
    grid_zeros[..4].copy_from_slice(b"PK\x03\x04");
    let mut grid_ones = [0xFFu8; 32];
    grid_ones[..4].copy_from_slice(b"PK\x03\x04");
    let mut grid_300_pk = Vec::with_capacity(300 * 4);
    for _ in 0..300 {
        grid_300_pk.extend_from_slice(b"PK\x03\x04");
    }

    for (label, nx, ny, grid_bytes) in [
        ("variant-a-zeros", 4usize, 4usize, grid_zeros.as_slice()),
        ("variant-b-0xff", 4usize, 4usize, grid_ones.as_slice()),
        ("variant-c-300x-pk", 30usize, 20usize, grid_300_pk.as_slice()),
    ] {
        let data_md5 = md5_hex(grid_bytes);
        let main_xml = build_valid_x3p_xml(nx, ny, &data_md5);
        let main_md5 = md5_hex(main_xml.as_bytes());
        let full_x3p = build_streaming_zip(&[
            ("bindata/data.bin", grid_bytes),
            ("main.xml", main_xml.as_bytes()),
            ("md5checksum.hex", main_md5.as_bytes()),
            ("bindata/extra.bin", &big_blob),
        ]);
        assert!(full_x3p.len() > DETECT_PREFIX_LEN, "{label}: archive must exceed 64 KiB");

        // Confirm archive is genuinely 100% first-party decode_surface-decodable!
        let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
        let decoded = decode_surface(&full_x3p, Some("valid.x3p"), &mut budget)
            .unwrap_or_else(|e| panic!("{label}: expected valid .x3p decode, got {e:?}"));
        match decoded {
            SurfaceData::Map(m) => {
                assert_eq!(m.nx as usize, nx);
                assert_eq!(m.ny as usize, ny);
            }
            SurfaceData::Profile(_) => panic!("{label}: expected SurfaceData::Map"),
        }

        // Slice strictly to DETECT_PREFIX_LEN (65,536 bytes): MUST NEVER be hijacked!
        let prefix = &full_x3p[..DETECT_PREFIX_LEN];
        for evil in [Some("renamed.plux"), Some("renamed.vk6"), Some("renamed.vk7")] {
            assert_eq!(
                sniff_vendor_surface_container(prefix, evil),
                None,
                "W2-BUG-1 regression ({label}): hijacked valid streaming .x3p as {evil:?}"
            );
        }
    }

    // 2. > 64 KiB ZIP64 (`comp_size = u32::MAX`) archive with PK\x03\x04 + 0xFFs in entry #1 and main.xml in entry #2.
    let zip64_x3p = build_zip64_stored_zip(&[
        ("bindata/data.bin", &grid_ones),
        ("main.xml", b"<ISO5436_2/>"),
        ("bindata/extra.bin", &big_blob),
    ]);
    assert!(zip64_x3p.len() > DETECT_PREFIX_LEN);
    let zip64_prefix = &zip64_x3p[..DETECT_PREFIX_LEN];
    for evil in [Some("renamed.plux"), Some("renamed.vk6"), Some("renamed.vk7")] {
        assert_eq!(
            sniff_vendor_surface_container(zip64_prefix, evil),
            None,
            "W2-BUG-1 regression (ZIP64): hijacked >64KiB ZIP64 .x3p as {evil:?}"
        );
    }

    // 3. > 64 KiB decode_surface-decodable .x3p with flags = 0 and forged local comp_size jumping
    //    over main.xml + md5checksum.hex directly onto entry #4's PK\x03\x04 header.
    let data_md5 = md5_hex(&grid_zeros);
    let main_xml = build_valid_x3p_xml(4, 4, &data_md5);
    let main_md5 = md5_hex(main_xml.as_bytes());
    let entry2_len = 30 + "main.xml".len() + main_xml.len();
    let entry3_len = 30 + "md5checksum.hex".len() + main_md5.len();
    let forged_jump = (grid_zeros.len() + entry2_len + entry3_len) as u32;
    let mismatch_x3p = build_stored_zip_with_local_comp_override(
        &[
            ("bindata/data.bin", &grid_zeros),
            ("main.xml", main_xml.as_bytes()),
            ("md5checksum.hex", main_md5.as_bytes()),
            ("bindata/extra.bin", &big_blob),
        ],
        forged_jump,
    );
    assert!(mismatch_x3p.len() > DETECT_PREFIX_LEN);
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    assert!(matches!(decode_surface(&mismatch_x3p, Some("valid.x3p"), &mut budget), Ok(SurfaceData::Map(_))));
    let mismatch_prefix = &mismatch_x3p[..DETECT_PREFIX_LEN];
    for evil in [Some("renamed.plux"), Some("renamed.vk6"), Some("renamed.vk7")] {
        assert_eq!(
            sniff_vendor_surface_container(mismatch_prefix, evil),
            None,
            "local/CD comp_size mismatch hijacked valid .x3p as {evil:?}"
        );
    }

    // 4. Genuine > 64 KiB vendor streaming .plux/.vk6/.vk7 containing PK\x03\x04 + 0x00/0xFF in
    //    payload (no protected entry) MUST STILL match SensofarPlu / KeyenceVk!
    for payload in [grid_zeros.as_slice(), grid_ones.as_slice()] {
        let vendor_stream = build_streaming_zip(&[("vendor_meta.bin", payload), ("vendor_height.bin", &big_blob)]);
        assert!(vendor_stream.len() > DETECT_PREFIX_LEN);
        let prefix = &vendor_stream[..DETECT_PREFIX_LEN];
        assert_eq!(sniff_vendor_surface_container(prefix, Some("scan.plux")).unwrap().format, F::SensofarPlu);
        assert_eq!(sniff_vendor_surface_container(prefix, Some("scan.vk6")).unwrap().format, F::KeyenceVk);
        assert_eq!(sniff_vendor_surface_container(prefix, Some("scan.vk7")).unwrap().format, F::KeyenceVk);
    }

    // 5. Path-prefix hardening (`./`, `/`, `_rels\.rels`) rejects prefixed protected entries while
    //    keeping nested non-root vendor paths (`vendor/main.xml`) free of false positives.
    for entry_name in ["./main.xml", "/main.xml", "./[Content_Types].xml", "_rels\\.rels", "./_RELS\\.RELS"] {
        let z = build_stored_zip(&[(entry_name, b"<x/>"), ("payload.bin", &big_blob)]);
        let p = &z[..DETECT_PREFIX_LEN];
        for evil in [Some("a.plux"), Some("a.vk6"), Some("a.vk7")] {
            assert_eq!(
                sniff_vendor_surface_container(p, evil),
                None,
                "prefixed entry {entry_name} hijacked as {evil:?}"
            );
        }
    }
    let nested_vendor = build_stored_zip(&[("vendor/main.xml", b"<v/>"), ("vendor/data.bin", &big_blob)]);
    let nested_prefix = &nested_vendor[..DETECT_PREFIX_LEN];
    assert_eq!(sniff_vendor_surface_container(nested_prefix, Some("scan.plux")).unwrap().format, F::SensofarPlu);

    // 6. Hostile 64 KiB DoS stress: 16,384 packed PK\x03\x04 headers and 64 KiB slash-prefix name -> 0 panics, 0 hangs.
    let mut packed_pk = Vec::with_capacity(DETECT_PREFIX_LEN);
    for _ in 0..(DETECT_PREFIX_LEN / 4) {
        packed_pk.extend_from_slice(b"PK\x03\x04");
    }
    assert_eq!(packed_pk.len(), DETECT_PREFIX_LEN);
    assert_eq!(sniff_vendor_surface_container(&packed_pk, Some("dos.plux")).unwrap().format, F::SensofarPlu);

    let mut slash_bomb = vec![b'/'; DETECT_PREFIX_LEN];
    slash_bomb[0..4].copy_from_slice(b"PK\x03\x04");
    slash_bomb[26..28].copy_from_slice(&60_000u16.to_le_bytes());
    let _ = sniff_vendor_surface_container(&slash_bomb, Some("dos.vk6"));
}
