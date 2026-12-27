#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_cad_ext::{
    read_acis_sat, read_jt, read_occt_brep, read_opennurbs_3dm, read_parasolid_xt, register_cad_ext_formats,
    sniff_vendor_cad_container, CadExtLimits, FORMAT_CAD_ACIS_SAT, FORMAT_CAD_JT, FORMAT_CAD_OCCT_BREP,
    FORMAT_CAD_OPENNURBS_3DM, FORMAT_CAD_PARASOLID_XT, OPENNURBS_MAGIC, PARASOLID_TEXT_MAGIC,
};
use fid_io_plugin::abi::{negotiate_version, HOST_CONTRACT_VERSION};
use fid_io_reg::{Registry, UntrustedText};

#[test]
fn parasolid_xt_parses_header_topology_and_points_and_rejects_truncation_or_binary_xb() {
    let xt = format!(
        "{}\n**PART1;\nMC=x86_64;OS=Linux;APPL=MetrologyMaven;SCH=SCH_3400143_34000;CUST\x1b=Escaped;\n**PART2;\nFILE=gauge_block.x_t;DATE=2026-12-24;\n**END_OF_HEADER\nT3400143\nBODY 1\nREGION 1\nSHELL 1\nFACE 1\nFACE 2\nLOOP 1\nEDGE 1\nVERTEX 1\nPOINT 1 0.000 0.000 0.000\nPOINT 2 0.050 0.025 0.010\nPLANE 1\n**END_OF_FILE\n",
        std::str::from_utf8(PARASOLID_TEXT_MAGIC).unwrap()
    );
    let doc = read_parasolid_xt(xt.as_bytes(), &CadExtLimits::default()).expect("read_parasolid_xt");
    assert_eq!(doc.format_id, FORMAT_CAD_PARASOLID_XT);
    assert_eq!(doc.unit_to_metres, 1.0);
    assert_eq!(doc.schema_version.as_display().to_string(), "SCH_3400143_34000");
    assert_eq!(doc.topology.bodies, 1);
    assert_eq!(doc.topology.faces, 2);
    assert_eq!(doc.topology.vertices, 1);
    assert_eq!(doc.topology.surfaces, 1);
    assert_eq!(doc.vertices_m.len(), 2);
    let aabb = doc.aabb.expect("aabb");
    assert_eq!(aabb.min(), [0.0, 0.0, 0.0]);
    assert_eq!(aabb.max(), [0.050, 0.025, 0.010]);
    assert_eq!(doc.metadata.get(&UntrustedText::new("appl")).unwrap().as_display().to_string(), "MetrologyMaven");
    // Custom header key containing ESC is safely wrapped in C6 UntrustedText!
    assert!(doc.metadata.keys().any(|k| k.as_display().to_string() == "cust\\u{1b}"));

    // Bit-identical D0 repeatability
    let doc2 = read_parasolid_xt(xt.as_bytes(), &CadExtLimits::default()).unwrap();
    assert_eq!(doc.source_digest, doc2.source_digest);
    assert_eq!(doc.content_digest, doc2.content_digest);

    // Truncated .x_t missing **END_OF_FILE fails closed!
    let truncated = xt.replace("**END_OF_FILE\n", "");
    assert_eq!(
        read_parasolid_xt(truncated.as_bytes(), &CadExtLimits::default()).unwrap_err().code(),
        "cad_ext.truncated"
    );

    // Binary .x_b cleanly redirects to sandboxed plugin contract
    assert_eq!(
        read_parasolid_xt(b"PARASOLID_BIN\x00\x01\x02", &CadExtLimits::default()).unwrap_err().code(),
        "cad_ext.requires_sandboxed_plugin"
    );
}

#[test]
fn acis_sat_parses_header_units_closed_entity_vocabulary_and_redirects_binary_sab() {
    let sat = "\
700 0 1 0
14 MetrologyMaven 11 ACIS 7.0 NT 24 Thu Dec 24 12:00:00 2026
1.0 9.9999999999999995e-007 1e-010
-0 body $-1 -1 $-1 $-1 #
-1 lump $-1 $-1 -2 -0 #
-2 shell $-1 $-1 $-1 -3 $-1 -1 #
-3 face $-1 $-1 -4 $-1 -2 -5 forward single #
-4 loop $-1 $-1 -6 -3 #
-5 plane-surface $-1 0 0 0 0 0 1 1 0 0 forward_v #
-6 edge $-1 -7 0 -8 10 $-1 -9 forward #
-7 vertex $-1 -6 -10 #
-8 vertex $-1 -6 -11 #
-9 straight-curve $-1 0 0 0 1 0 0 #
-10 point $-1 10.0 20.0 30.0 #
-11 point $-1 40.0 50.0 60.0 #
-12 hostile\x1b_custom_entity $-1 #
End-of-ACIS-data
";
    let doc = read_acis_sat(sat.as_bytes(), &CadExtLimits::default()).expect("read_acis_sat");
    assert_eq!(doc.format_id, FORMAT_CAD_ACIS_SAT);
    assert_eq!(doc.schema_version.as_display().to_string(), "700");
    assert!((doc.unit_to_metres - 0.001).abs() < 1e-18);
    assert_eq!(doc.topology.bodies, 1);
    assert_eq!(doc.topology.lumps_or_solids, 1);
    assert_eq!(doc.topology.shells, 1);
    assert_eq!(doc.topology.faces, 1);
    assert_eq!(doc.topology.edges, 1);
    assert_eq!(doc.topology.vertices, 2);
    assert_eq!(doc.topology.curves, 1);
    assert_eq!(doc.topology.surfaces, 1);
    // Arbitrary/hostile entity token is bucketed into closed-vocabulary "other" (never leaked as key!).
    assert_eq!(doc.entity_counts.get("other"), Some(&1));
    assert!(!doc.entity_counts.keys().any(|k| k.contains("hostile")));
    let aabb = doc.aabb.expect("aabb");
    assert!((aabb.min()[0] - 0.010).abs() < 1e-15);
    assert!((aabb.max()[2] - 0.060).abs() < 1e-15);

    assert_eq!(
        read_acis_sat(b"ACIS BinaryFile\x00\x01", &CadExtLimits::default()).unwrap_err().code(),
        "cad_ext.requires_sandboxed_plugin"
    );
}

#[test]
fn occt_brep_parses_tshapes_scales_vertices_and_rejects_bad_ve_tolerance() {
    let brep = "\
DBRep_DrawableShape

CASCADE Topology V1, (c) Matra-Datavision
Locations 0
Curve2ds 0
Curves 1
1 0 0 0 1 0 0
Polygon3D 0
Surfaces 1
1 0 0 0 0 0 1 1 0 0 0 1 0
Triangulations 0

TShapes 5
Ve
1e-07
0 0 0
0 0
0101101
*
Ve
1e-07
100 50 25
0 0
0101101
*
Ed
1e-07 1 1 0
0
0101000
-1 0 +2 0 *
Wi
0101000
+3 0 *
Fa
0 1e-07 1 0
0101000
+4 0 *

+5 1 0
";
    let doc = read_occt_brep(brep.as_bytes(), 0.001, &CadExtLimits::default()).expect("read_occt_brep");
    assert_eq!(doc.format_id, FORMAT_CAD_OCCT_BREP);
    assert_eq!(doc.topology.vertices, 2);
    assert_eq!(doc.topology.edges, 1);
    assert_eq!(doc.topology.loops_or_wires, 1);
    assert_eq!(doc.topology.faces, 1);
    assert_eq!(doc.topology.curves, 1);
    assert_eq!(doc.topology.surfaces, 1);
    let aabb = doc.aabb.expect("aabb");
    assert_eq!(aabb.min(), [0.0, 0.0, 0.0]);
    assert!((aabb.max()[0] - 0.100).abs() < 1e-15);
    assert!((aabb.max()[1] - 0.050).abs() < 1e-15);
    assert!((aabb.max()[2] - 0.025).abs() < 1e-15);

    // Mismatched TShapes count and negative Ve tolerance both fail closed
    let bad = brep.replace("TShapes 5", "TShapes 99");
    assert_eq!(
        read_occt_brep(bad.as_bytes(), 0.001, &CadExtLimits::default()).unwrap_err().code(),
        "cad_ext.invalid_entity"
    );
    let neg_tol = brep.replacen("1e-07", "-1.0", 1);
    assert_eq!(
        read_occt_brep(neg_tol.as_bytes(), 0.001, &CadExtLimits::default()).unwrap_err().code(),
        "cad_ext.invalid_entity"
    );
}

#[test]
fn opennurbs_3dm_parses_v4_32bit_and_v70_64bit_chunk_streams() {
    let mut b7 = Vec::new();
    b7.extend_from_slice(OPENNURBS_MAGIC);
    b7.extend_from_slice(b"      70");
    let comment = b"Metrology Maven Rhino7 Calibration Fixture";
    b7.extend_from_slice(&0x0000_0001u32.to_le_bytes());
    b7.extend_from_slice(&(comment.len() as i64).to_le_bytes());
    b7.extend_from_slice(comment);
    b7.extend_from_slice(&0x00B0_0000u32.to_le_bytes());
    b7.extend_from_slice(&4i64.to_le_bytes());
    b7.extend_from_slice(&[1, 2, 3, 4]);
    b7.extend_from_slice(&0x8000_0042u32.to_le_bytes());
    b7.extend_from_slice(&99i32.to_le_bytes());
    b7.extend_from_slice(&0x0000_7FFFu32.to_le_bytes());
    b7.extend_from_slice(&0i64.to_le_bytes());

    let doc7 = read_opennurbs_3dm(&b7, &CadExtLimits::default()).expect("read_opennurbs_3dm v70");
    assert_eq!(doc7.format_id, FORMAT_CAD_OPENNURBS_3DM);
    assert_eq!(doc7.schema_version.as_display().to_string(), "70");
    assert_eq!(doc7.topology.bodies, 1);
    assert_eq!(
        doc7.metadata.get(&UntrustedText::new("comment")).unwrap().as_display().to_string(),
        "Metrology Maven Rhino7 Calibration Fixture"
    );

    let mut b4 = Vec::new();
    b4.extend_from_slice(OPENNURBS_MAGIC);
    b4.extend_from_slice(b"       4");
    b4.extend_from_slice(&0x0000_7FFFu32.to_le_bytes());
    b4.extend_from_slice(&0i32.to_le_bytes());
    let doc4 = read_opennurbs_3dm(&b4, &CadExtLimits::default()).expect("read_opennurbs_3dm v4");
    assert_eq!(doc4.schema_version.as_display().to_string(), "4");

    assert_eq!(
        read_opennurbs_3dm(&b7[..b7.len() - 12], &CadExtLimits::default()).unwrap_err().code(),
        "cad_ext.truncated"
    );
}

#[test]
fn jt_iso_14306_parses_v9_le_and_v10_be_toc_and_rejects_oob_segments() {
    let mut jt9 = Vec::new();
    let mut hdr = *b"Version 9.5 JT   Metrology Maven ISO 14306 Test                                 ";
    hdr[78] = b'\r';
    hdr[79] = b'\n';
    jt9.extend_from_slice(&hdr);
    jt9.push(0);
    jt9.extend_from_slice(&0i32.to_le_bytes());
    let seg1_off: i32 = 105;
    let seg1_len: i32 = 16;
    let seg2_off: i32 = 121;
    let seg2_len: i32 = 24;
    let toc_off: i32 = 145;
    jt9.extend_from_slice(&toc_off.to_le_bytes());
    jt9.extend_from_slice(&[0x11u8; 16]);
    jt9.extend_from_slice(&[0xAAu8; 16]);
    jt9.extend_from_slice(&[0xBBu8; 24]);
    jt9.extend_from_slice(&2u32.to_le_bytes());
    jt9.extend_from_slice(&[0x11u8; 16]);
    jt9.extend_from_slice(&seg1_off.to_le_bytes());
    jt9.extend_from_slice(&seg1_len.to_le_bytes());
    jt9.extend_from_slice(&(1u32 << 24).to_le_bytes());
    jt9.extend_from_slice(&[0x22u8; 16]);
    jt9.extend_from_slice(&seg2_off.to_le_bytes());
    jt9.extend_from_slice(&seg2_len.to_le_bytes());
    jt9.extend_from_slice(&(17u32 << 24).to_le_bytes());

    let sum9 = read_jt(&jt9, &CadExtLimits::default()).expect("read_jt v9.5");
    assert_eq!(sum9.major_version, 9);
    assert!(sum9.little_endian);
    assert_eq!(sum9.segments.len(), 2);
    assert_eq!(sum9.segments[0].segment_type, "LogicalSceneGraph");
    assert_eq!(sum9.segments[1].segment_type, "XtBRep");
    assert_eq!(sum9.document.topology.bodies, 1);

    let mut jt10 = Vec::new();
    let hdr10 = *b"Version 10.0 JT  Metrology Maven ISO 14306 v10 Test                             ";
    jt10.extend_from_slice(&hdr10);
    jt10.push(1);
    jt10.extend_from_slice(&0i32.to_be_bytes());
    jt10.extend_from_slice(&125i64.to_be_bytes());
    jt10.extend_from_slice(&[0x33u8; 16]);
    jt10.extend_from_slice(&[0xCCu8; 16]);
    jt10.extend_from_slice(&1u32.to_be_bytes());
    jt10.extend_from_slice(&[0x44u8; 16]);
    jt10.extend_from_slice(&109i64.to_be_bytes());
    jt10.extend_from_slice(&16u32.to_be_bytes());
    jt10.extend_from_slice(&(3u32 << 24).to_be_bytes());

    let sum10 = read_jt(&jt10, &CadExtLimits::default()).expect("read_jt v10.0 BE");
    assert_eq!(sum10.major_version, 10);
    assert!(!sum10.little_endian);
    assert_eq!(sum10.segments[0].segment_type, "PmiData");

    let mut bad_jt = jt10.clone();
    let len_pos = 125 + 4 + 16 + 8;
    bad_jt[len_pos..len_pos + 4].copy_from_slice(&999_999u32.to_be_bytes());
    assert_eq!(read_jt(&bad_jt, &CadExtLimits::default()).unwrap_err().code(), "cad_ext.truncated");
}

#[test]
fn registry_detects_all_five_cad_ext_formats_and_plugin_sniffer_validates_abi() {
    let mut reg = Registry::new();
    let descs = register_cad_ext_formats(&mut reg).expect("register_cad_ext_formats");
    assert_eq!(descs.len(), 5);

    assert_eq!(reg.detect(PARASOLID_TEXT_MAGIC, 54, None, None).unwrap().as_str(), FORMAT_CAD_PARASOLID_XT);
    assert_eq!(reg.detect(b"700 0 1 0\n10 App 10 ACIS 7.0\n", 29, None, None).unwrap().as_str(), FORMAT_CAD_ACIS_SAT);
    assert_eq!(reg.detect(b"DBRep_DrawableShape\n", 20, None, None).unwrap().as_str(), FORMAT_CAD_OCCT_BREP);
    assert_eq!(reg.detect(OPENNURBS_MAGIC, 24, None, None).unwrap().as_str(), FORMAT_CAD_OPENNURBS_3DM);
    assert_eq!(reg.detect(b"Version 9.5 JT   Test\n", 22, None, None).unwrap().as_str(), FORMAT_CAD_JT);

    let samples: [(&[u8], &str, &[u8]); 6] = [
        (b"V5_CFV2\x00\x01\x02", "cad-catia-v5", b"V5_CFV2"),
        (b"#UGC:2 001\n", "cad-creo-proe", b"#UGC:2"),
        (b"ACIS BinaryFile\x00", "cad-acis-sab", b"ACIS BinaryFile"),
        (b"ASM BinaryFile\x00", "cad-acis-sab", b"ASM BinaryFile"),
        (b"PARASOLID_BIN\x00", "cad-parasolid-xb", b"PARASOLID_BIN"),
        (b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1\x00\x00", "cad-ole2-vendor", b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1"),
    ];
    for (bytes, expected_id, expected_magic) in samples {
        let sniff = sniff_vendor_cad_container(bytes).expect("must sniff vendor container");
        assert_eq!(sniff.format_id, expected_id);
        assert_eq!(sniff.magic_bytes, expected_magic);
        let plugin_desc = sniff.build_plugin_descriptor("1.0.0", 256 * 1024 * 1024, 30_000).expect("valid ABI desc");
        assert_eq!(plugin_desc.formats[0].signatures[0].bytes, expected_magic);
        negotiate_version(HOST_CONTRACT_VERSION, plugin_desc.contract).expect("compatible ABI");
    }
    assert!(sniff_vendor_cad_container(b"ISO-10303-21;\n").is_none());
}
