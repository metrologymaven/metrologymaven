//! Integration tests for `fid-io-reg` registration, workspace-wide coexistence, `fid-io-plugin`
//! ABI `1.0` descriptor validation, and hostile `sniff_vendor_dim_container` security/DoS checks.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_io_plugin::abi::{
    negotiate_version, AbiError, ByteSignature, ContractVersion, PluginDescriptor, PluginFormatSpec, RequestedCaps,
    HOST_CONTRACT_VERSION,
};
use fid_io_reg::detect::{MAX_DESCRIPTORS, MAX_OPTIONS_SCHEMA_BYTES};
use fid_io_reg::{
    DetectError, Direction, FormatDescriptor, FormatId, Matcher, Origin, Phase, ReaderId, Registry, Signature,
    VersionRange, VersionToken, DETECT_PREFIX_LEN,
};
use fid_io_vendor_dim::{
    plugin_spec_for_format, register_vendor_dim_formats, sniff_vendor_dim_container, validate_plugin_descriptor,
    DimFormat,
};

const OLE2: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0, 0, 0];

const FIRST_PARTY_FORMATS: [DimFormat; 8] = [
    DimFormat::LeicaPts,
    DimFormat::LeicaPtx,
    DimFormat::ZeissCalypsoTable,
    DimFormat::AutoCadDxf,
    DimFormat::VdaFs,
    DimFormat::DmisOutput,
    DimFormat::PcDmisGeneric,
    DimFormat::AsciiXyz,
];

const PLUGIN_FORMATS: [DimFormat; 9] = [
    DimFormat::FaroFlsBinary,
    DimFormat::ZeissGomAtos,
    DimFormat::PcDmisStats,
    DimFormat::SpatialAnalyzer,
    DimFormat::PolyWorksPif,
    DimFormat::MitutoyoGeo,
    DimFormat::CamioNfl,
    DimFormat::MetrologX4,
    DimFormat::OgpRtn,
];

fn synthetic_desc(id: &str, sigs: Vec<Signature>, exts: &[&str], phase: u8, origin: Origin) -> FormatDescriptor {
    FormatDescriptor::new(
        FormatId::new(id).unwrap(),
        VersionRange::new("1", "*").unwrap(),
        sigs,
        exts.iter().map(|s| (*s).to_string()).collect(),
        CValue::Obj(BTreeMap::new()),
        Phase::new(phase).unwrap(),
        origin,
        Direction::Import,
    )
    .unwrap()
}

fn build_local_zip_header(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(30 + name.len());
    out.extend_from_slice(b"PK\x03\x04");
    out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name);
    out
}

fn build_cd_zip_header(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(46 + name.len());
    out.extend_from_slice(b"PK\x01\x02");
    out.extend_from_slice(&[0u8; 24]);
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(name);
    out
}

fn build_cd_zip_header_with_comment(name: &[u8], comment: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(46 + name.len() + comment.len());
    out.extend_from_slice(b"PK\x01\x02");
    out.extend_from_slice(&[0u8; 24]);
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(comment.len() as u16).to_le_bytes());
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(name);
    out.extend_from_slice(comment);
    out
}

fn build_eocd(cd_size: u32, cd_offset: u32, comment: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(22 + comment.len());
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&(comment.len() as u16).to_le_bytes());
    out.extend_from_slice(comment);
    out
}

fn build_zip64_eocd(cd_size: u64, cd_offset: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(56);
    out.extend_from_slice(b"PK\x06\x06");
    out.extend_from_slice(&44u64.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&2u64.to_le_bytes());
    out.extend_from_slice(&2u64.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out
}

fn build_zip64_locator(z64_eocd_offset: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    out.extend_from_slice(b"PK\x06\x07");
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&z64_eocd_offset.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out
}

#[test]
fn register_vendor_dim_formats_is_atomic_and_registers_eight_first_party_formats() {
    let mut reg = Registry::new();
    let registered = register_vendor_dim_formats(&mut reg).unwrap();
    assert_eq!(registered.len(), 8);
    assert_eq!(reg.len(), 8);
    for desc in &registered {
        assert_eq!(desc.origin(), Origin::FirstParty);
        assert_eq!(desc.direction(), Direction::Import);
        assert_eq!(desc.phase(), Phase::new(2).unwrap());
        assert!(!desc.extensions().iter().any(|e| e == "asc" || e == "xml"));
    }

    // Re-registering fails with Duplicate without mutating the registry.
    let err = register_vendor_dim_formats(&mut reg).unwrap_err();
    assert!(matches!(err, DetectError::Duplicate { .. }));
    assert_eq!(reg.len(), 8);

    // Atomic pre-check: pre-registering the 8th descriptor (`dim.ascii.xyz`) leaves reg.len() == 1.
    let mut partial = Registry::new();
    partial.register(synthetic_desc("dim.ascii.xyz", vec![], &["xyz"], 2, Origin::FirstParty)).unwrap();
    let err = register_vendor_dim_formats(&mut partial).unwrap_err();
    assert!(matches!(err, DetectError::Duplicate { ref id, .. } if id.as_str() == "dim.ascii.xyz"));
    assert_eq!(partial.len(), 1);

    // Atomic capacity pre-check: when fewer than 8 slots remain, registration fails without partial mutation.
    let mut almost_full = Registry::new();
    let fill = MAX_DESCRIPTORS - 3;
    for i in 0..fill {
        let id = format!("synthetic.filler.{i}");
        almost_full.register(synthetic_desc(&id, vec![], &[], 2, Origin::FirstParty)).unwrap();
    }
    let err = register_vendor_dim_formats(&mut almost_full).unwrap_err();
    assert!(matches!(err, DetectError::Invalid { field: "registry", .. }));
    assert_eq!(almost_full.len(), fill);
}

#[test]
fn magic_detection_and_named_dispatch_for_all_eight_first_party_formats() {
    let mut reg = Registry::new();
    register_vendor_dim_formats(&mut reg).unwrap();

    // Magic-detected formats.
    for (sample, name, expected) in [
        (b"AutoCAD Binary DXF\r\n\x1a\0\x01".as_slice(), Some("part.dxf"), "dim.dxf"),
        (b"0\nSECTION\n2\nHEADER\n".as_slice(), Some("part.dxf"), "dim.dxf"),
        (b"0\r\nSECTION\r\n2\r\nHEADER\r\n".as_slice(), Some("part.dxf"), "dim.dxf"),
        (b"  0\nSECTION\n2\nENTITIES\n".as_slice(), Some("part.dxf"), "dim.dxf"),
        (b"  0\r\nSECTION\r\n2\r\nENTITIES\r\n".as_slice(), Some("part.dxf"), "dim.dxf"),
        (b"999\ncomment\n0\nSECTION\n2\nENTITIES\n".as_slice(), Some("part.dxf"), "dim.dxf"),
        (b"999\r\ncomment\r\n0\r\nSECTION\r\n2\r\nENTITIES\r\n".as_slice(), Some("part.dxf"), "dim.dxf"),
        (b"PART = HEADER / 20\n".as_slice(), Some("part.vda"), "dim.vda-fs"),
        (b"PART=HEADER/20\n".as_slice(), Some("part.vda"), "dim.vda-fs"),
        (b"PART = HEADER/20\n".as_slice(), Some("part.vda"), "dim.vda-fs"),
        (b"PART=HEADER / 20\n".as_slice(), Some("part.vda"), "dim.vda-fs"),
        (b"FILNAM/'PART'\nUNITS/MM,ANGDEC\nENDFIL\n".as_slice(), Some("run.dmo"), "dim.dmis.dmo"),
        (b"filnam/'part'\nENDFIL\n".as_slice(), Some("run.dmo"), "dim.dmis.dmo"),
        (b"$$ header remark\nFILNAM/'PART'\nENDFIL\n".as_slice(), Some("run.dmo"), "dim.dmis.dmo"),
        (b"$$ header remark\nfilnam/'part'\nENDFIL\n".as_slice(), Some("run.dmo"), "dim.dmis.dmo"),
    ] {
        let got = reg.detect(sample, sample.len() as u64, name, None).unwrap();
        assert_eq!(got.as_str(), expected, "failed for {name:?}");
    }

    // Empty-signature formats: Unknown without `named`, exact Ok with `named`.
    for (id_str, sample, name) in [
        ("dim.leica.pts", b"1\n1 2 3\n".as_slice(), Some("scan.pts")),
        ("dim.leica.ptx", b"1\n1\n0 0 0\n".as_slice(), Some("scan.ptx")),
        ("dim.zeiss.calypso-table", b"Name\tFound\nB1\t1.0\nEND\n".as_slice(), Some("p_chr.txt")),
        ("dim.hexagon.pcdmis-generic", b"POS7 AX:X, 1, 0.1, 0.1, 1, 0, 0\n".as_slice(), Some("rep.txt")),
        ("dim.ascii.xyz", b"1.0 2.0 3.0\n".as_slice(), Some("scan.xyz")),
    ] {
        assert!(matches!(reg.detect(sample, sample.len() as u64, name, None), Err(DetectError::Unknown)));
        let id = FormatId::new(id_str).unwrap();
        let got = reg.detect(sample, sample.len() as u64, name, Some(&id)).unwrap();
        assert_eq!(got.as_str(), id_str);
    }
}

#[test]
fn full_workspace_coexistence_zero_collisions_and_zero_poisoning() {
    let mut reg = Registry::new();

    // 1. Register all 8 first-party dimensional formats.
    register_vendor_dim_formats(&mut reg).unwrap();

    // 2. Register all 9 dimensional vendor plugins under Origin::Plugin.
    for fmt in PLUGIN_FORMATS {
        let sniff = plugin_spec_for_format(fmt).unwrap();
        sniff.register_plugin(&mut reg, "1.0.0", 64 * 1024 * 1024, 5_000).unwrap();
    }

    // 3. Register simulated sibling workspace descriptors (fid-io-surface, fid-io-cad-ext,
    //    fid-io-ct, fid-io-mesh, fid-mig, fid-io-res) in the SAME Registry.
    let siblings = vec![
        // fid-io-surface
        synthetic_desc(
            "surface.zygo.ascii",
            vec![Signature::new(0, Matcher::Bytes(b"Zygo ASCII Data File".to_vec()), 95).unwrap()],
            &["asc", "dat", "txt"],
            3,
            Origin::FirstParty,
        ),
        synthetic_desc(
            "surface.zygo.xyz",
            vec![Signature::new(0, Matcher::Bytes(b"Zygo XYZ Data File".to_vec()), 95).unwrap()],
            &["txt", "xyz"],
            3,
            Origin::FirstParty,
        ),
        synthetic_desc(
            "surface.wyko.ascii",
            vec![Signature::new(0, Matcher::Bytes(b"Wyko ASCII Data File".to_vec()), 95).unwrap()],
            &["asc"],
            3,
            Origin::FirstParty,
        ),
        synthetic_desc("surface.x3p", vec![], &["x3p"], 3, Origin::FirstParty),
        // fid-io-cad-ext (including cad-ole2-vendor at plugin priority 50!)
        synthetic_desc(
            "cad-acis-sat",
            vec![Signature::new(0, Matcher::Contains { needle: b"ACIS".to_vec(), window: 256 }, 85).unwrap()],
            &["sat"],
            2,
            Origin::FirstParty,
        ),
        synthetic_desc(
            "cad-jt",
            vec![Signature::new(0, Matcher::Contains { needle: b" JT ".to_vec(), window: 64 }, 90).unwrap()],
            &["jt"],
            2,
            Origin::FirstParty,
        ),
        synthetic_desc(
            "cad-ole2-vendor",
            vec![Signature::new(0, Matcher::Bytes(OLE2[..8].to_vec()), 50).unwrap()],
            &["iam", "ipt", "par", "prt", "sldasm", "sldprt"],
            2,
            Origin::Plugin,
        ),
        // fid-io-ct
        synthetic_desc(
            "ct-metaimage",
            vec![
                Signature::new(0, Matcher::Contains { needle: b"ObjectType = Image".to_vec(), window: 256 }, 90)
                    .unwrap(),
                Signature::new(0, Matcher::Contains { needle: b"ObjectType=Image".to_vec(), window: 256 }, 90).unwrap(),
            ],
            &["mhd", "mha"],
            2,
            Origin::FirstParty,
        ),
        synthetic_desc(
            "ct-zeiss-pcr",
            vec![Signature::new(0, Matcher::Contains { needle: b"Volume_SizeX".to_vec(), window: 512 }, 85).unwrap()],
            &["pcr"],
            2,
            Origin::FirstParty,
        ),
        synthetic_desc(
            "ct-tiff-stack",
            vec![
                Signature::new(0, Matcher::Bytes(b"II*\0".to_vec()), 80).unwrap(),
                Signature::new(0, Matcher::Bytes(b"MM\0*".to_vec()), 80).unwrap(),
            ],
            &["tif", "tiff"],
            2,
            Origin::FirstParty,
        ),
        // fid-io-mesh (existing + planned glTF/GLB/OFF)
        synthetic_desc(
            "mesh-ply",
            vec![Signature::new(0, Matcher::Bytes(b"ply\n".to_vec()), 90).unwrap()],
            &["ply"],
            1,
            Origin::FirstParty,
        ),
        synthetic_desc("mesh-obj", vec![], &["obj"], 1, Origin::FirstParty),
        synthetic_desc("mesh-3mf", vec![], &["3mf"], 1, Origin::FirstParty),
        synthetic_desc(
            "mesh-glb",
            vec![Signature::new(0, Matcher::Bytes(b"glTF".to_vec()), 95).unwrap()],
            &["glb"],
            2,
            Origin::FirstParty,
        ),
        synthetic_desc("mesh-gltf", vec![], &["gltf"], 2, Origin::FirstParty),
        synthetic_desc(
            "mesh-off",
            vec![Signature::new(0, Matcher::Bytes(b"OFF\n".to_vec()), 88).unwrap()],
            &["off"],
            2,
            Origin::FirstParty,
        ),
        // fid-mig & fid-io-res
        synthetic_desc(
            "dmis-output",
            vec![
                Signature::new(0, Matcher::Contains { needle: b"\nFA(".to_vec(), window: 1024 }, 10).unwrap(),
                Signature::new(0, Matcher::Contains { needle: b"\nTA(".to_vec(), window: 1024 }, 10).unwrap(),
            ],
            &["dmi", "dmis", "dmo"],
            1,
            Origin::FirstParty,
        ),
        synthetic_desc(
            "qif-project",
            vec![Signature::new(0, Matcher::Contains { needle: b"<QIFDocument".to_vec(), window: 1024 }, 10).unwrap()],
            &["qif", "xml"],
            1,
            Origin::FirstParty,
        ),
        synthetic_desc(
            "xlsx-workbook",
            vec![Signature::new(0, Matcher::Bytes(b"PK\x03\x04".to_vec()), 1).unwrap()],
            &["xlsm", "xlsx"],
            1,
            Origin::FirstParty,
        ),
    ];
    for d in siblings {
        reg.register(d).unwrap();
    }

    // Zygo/Wyko surface files still resolve cleanly to fid-io-surface (zero Mismatch/Ambiguous).
    let zygo_xyz = b"Zygo XYZ Data File - Format 1\n1 2 3\n";
    assert_eq!(
        reg.detect(zygo_xyz, zygo_xyz.len() as u64, Some("surf.xyz"), None).unwrap().as_str(),
        "surface.zygo.xyz"
    );
    let zygo_asc = b"Zygo ASCII Data File - Format 1\n1 2 3\n";
    assert_eq!(
        reg.detect(zygo_asc, zygo_asc.len() as u64, Some("surf.txt"), None).unwrap().as_str(),
        "surface.zygo.ascii"
    );
    assert_eq!(
        reg.detect(zygo_asc, zygo_asc.len() as u64, Some("surf.asc"), None).unwrap().as_str(),
        "surface.zygo.ascii"
    );
    let wyko = b"Wyko ASCII Data File\n1 2 3\n";
    assert_eq!(reg.detect(wyko, wyko.len() as u64, Some("surf.asc"), None).unwrap().as_str(), "surface.wyko.ascii");

    // DXF with 999 comment mentioning BOTH "ACIS" and " JT " resolves to dim.dxf (prio 91 > 90 > 85).
    let dxf_comment = b"999\nACIS JT \n0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n";
    assert_eq!(reg.detect(dxf_comment, dxf_comment.len() as u64, Some("part.dxf"), None).unwrap().as_str(), "dim.dxf");

    // DMIS .dmo with comment mentioning "ACIS JT " + FA()/TA() resolves to dim.dmis.dmo (91 > 90 > 85 > 10).
    let dmo_sample = b"$$ ACIS JT \nFILNAM/'P'\nFA(H)=FEAT/POINT,CART,0,0,0,0,0,1\nTA(B)=TOL/DIAM,0.1,INTOL\nENDFIL\n";
    assert_eq!(
        reg.detect(dmo_sample, dmo_sample.len() as u64, Some("part.dmo"), None).unwrap().as_str(),
        "dim.dmis.dmo"
    );

    // OLE2 .sldprt resolves to cad-ole2-vendor; OLE2 .fls triggers Mismatch (NOT misidentified as SOLIDWORKS!)
    // and succeeds via named dispatch.
    assert_eq!(reg.detect(OLE2, OLE2.len() as u64, Some("part.sldprt"), None).unwrap().as_str(), "cad-ole2-vendor");
    let fls_err = reg.detect(OLE2, OLE2.len() as u64, Some("scan.fls"), None).unwrap_err();
    assert!(matches!(fls_err, DetectError::Mismatch { ref detected, .. } if detected.as_str() == "cad-ole2-vendor"));
    let fls_id = FormatId::new("dim.faro.fls").unwrap();
    assert_eq!(reg.detect(OLE2, OLE2.len() as u64, Some("scan.fls"), Some(&fls_id)).unwrap().as_str(), "dim.faro.fls");

    // Generic text with "MAX:" is NEVER hijacked by dim.hexagon.pcdmis-generic.
    let max_txt = b"MAX: 100\nBBOX_MAX: 1.0\n";
    assert!(matches!(reg.detect(max_txt, max_txt.len() as u64, Some("notes.txt"), None), Err(DetectError::Unknown)));

    // QIF XML remains intact.
    let qif = b"<?xml version=\"1.0\"?><QIFDocument/>";
    assert_eq!(reg.detect(qif, qif.len() as u64, Some("part.xml"), None).unwrap().as_str(), "qif-project");

    // FIX-4 strict non-tying priority hierarchy: DXF (95/94/93) > DMIS (94/92) > VDA-FS (91) >
    // cad-jt / ct-metaimage (90) > cad-acis-sat (85) > plugins (50) > dmis-output (10).
    let dxf_with_vda_after = b"0\nSECTION\n999\nExport = HEADER / 20\n2\nENTITIES\n";
    assert_eq!(
        reg.detect(dxf_with_vda_after, dxf_with_vda_after.len() as u64, Some("part.dxf"), None).unwrap().as_str(),
        "dim.dxf"
    );

    let dxf_with_vda_before = b"999\nExport = HEADER / 20\n0\nSECTION\n2\nENTITIES\n";
    for name in [Some("part.dxf"), None] {
        assert_eq!(
            reg.detect(dxf_with_vda_before, dxf_with_vda_before.len() as u64, name, None).unwrap().as_str(),
            "dim.dxf"
        );
    }

    let dxf_with_filnam = b"999\nFILNAM/export\n0\nSECTION\n2\nENTITIES\n";
    for name in [Some("part.dxf"), None] {
        assert_eq!(reg.detect(dxf_with_filnam, dxf_with_filnam.len() as u64, name, None).unwrap().as_str(), "dim.dxf");
    }

    let dxf_combined_hostile = b"999\nACIS JT FILNAM/ = HEADER / ObjectType = Image\n0\nSECTION\n2\nENTITIES\n";
    for name in [Some("part.dxf"), None] {
        assert_eq!(
            reg.detect(dxf_combined_hostile, dxf_combined_hostile.len() as u64, name, None).unwrap().as_str(),
            "dim.dxf"
        );
    }

    let dmo_comment_vda = b"$$ Exported = HEADER / 5\nFILNAM/'P'\nFA(H)=FEAT/POINT,CART,0,0,0,0,0,1\nENDFIL\n";
    assert_eq!(
        reg.detect(dmo_comment_vda, dmo_comment_vda.len() as u64, Some("part.dmo"), None).unwrap().as_str(),
        "dim.dmis.dmo"
    );

    let dmo_filnam_vda = b"FILNAM/'A = HEADER / B'\nFA(H)=FEAT/POINT,CART,0,0,0,0,0,1\nENDFIL\n";
    assert_eq!(
        reg.detect(dmo_filnam_vda, dmo_filnam_vda.len() as u64, Some("part.dmo"), None).unwrap().as_str(),
        "dim.dmis.dmo"
    );

    let dmo_bom = b"\xef\xbb\xbfFILNAM/'P'\nFA(H)=FEAT/POINT,CART,0,0,0,0,0,1\nENDFIL\n";
    assert_eq!(reg.detect(dmo_bom, dmo_bom.len() as u64, Some("part.dmo"), None).unwrap().as_str(), "dim.dmis.dmo");
    let dmo_bom_lower = b"\xef\xbb\xbffilnam/'p'\nFA(H)=FEAT/POINT,CART,0,0,0,0,0,1\nENDFIL\n";
    assert_eq!(
        reg.detect(dmo_bom_lower, dmo_bom_lower.len() as u64, Some("part.dmo"), None).unwrap().as_str(),
        "dim.dmis.dmo"
    );
}

#[test]
fn abi_1_0_json_roundtrip_and_poisoned_plugin_rejection() {
    // All 8 first-party formats return None from plugin_spec_for_format.
    for fmt in FIRST_PARTY_FORMATS {
        assert!(plugin_spec_for_format(fmt).is_none(), "{fmt:?} must be first-party");
    }

    // All 9 plugin formats build valid ABI 1.0 descriptors with empty signatures and JSON round-trip.
    for fmt in PLUGIN_FORMATS {
        let sniff = plugin_spec_for_format(fmt).unwrap();
        assert!(sniff.descriptor_signatures.is_empty(), "{fmt:?} must emit zero descriptor signatures");
        assert_eq!(sniff.required_contract, HOST_CONTRACT_VERSION);
        assert_eq!(sniff.format_id, fmt.registry_id());
        let desc = sniff.build_plugin_descriptor("1.0.0", 32 * 1024 * 1024, 3_000).unwrap();
        negotiate_version(HOST_CONTRACT_VERSION, desc.contract).unwrap();
        validate_plugin_descriptor(&desc).unwrap();
        let json = desc.to_canonical_json().unwrap();
        let decoded = PluginDescriptor::from_json(&json).unwrap();
        assert_eq!(decoded, desc);
    }

    // Helper to build a forged plugin descriptor for rejection testing.
    let forged =
        |format_id: &str, sigs: Vec<ByteSignature>, exts: Vec<&str>, contract: ContractVersion| PluginDescriptor {
            plugin_id: ReaderId::new("fid.plugin.forged.test").unwrap(),
            version: VersionToken::new("1.0.0").unwrap(),
            contract,
            formats: vec![PluginFormatSpec {
                format_id: FormatId::new(format_id).unwrap(),
                direction: Direction::Import,
                version_min: "*".to_string(),
                version_max: "*".to_string(),
                signatures: sigs,
                extensions: exts.into_iter().map(str::to_string).collect(),
                options_schema: CValue::Obj(BTreeMap::new()),
                phase: Phase::new(2).unwrap(),
            }],
            requested_caps: RequestedCaps { max_memory_bytes: 1024 * 1024, max_wall_ms: 1000 },
        };

    // Reject all poisoned generic container & open-format magics.
    for poison in [
        &OLE2[..8],
        b"PK\x03\x04".as_slice(),
        b"PK".as_slice(),
        b"<?xml".as_slice(),
        b"<?XML".as_slice(),
        b"<".as_slice(),
        b"II\x2A\x00".as_slice(),
        b"MM\x00\x2A".as_slice(),
        b"\x89HDF\r\n\x1A\n".as_slice(),
        b"{".as_slice(),
        b"[".as_slice(),
        b"%PDF-".as_slice(),
        b"\x89PNG\r\n\x1a\n".as_slice(),
        b"ISO-10303-21;".as_slice(),
        b"ASTM-E57".as_slice(),
        b"LASF".as_slice(),
        b"glTF".as_slice(),
        b"ply\n".as_slice(),
        b"ply\r\n".as_slice(),
    ] {
        let d = forged(
            "dim.vendor.evil",
            vec![ByteSignature { offset: 0, bytes: poison.to_vec() }],
            vec!["evl"],
            HOST_CONTRACT_VERSION,
        );
        assert!(validate_plugin_descriptor(&d).is_err(), "poisoned sig {poison:?} was accepted");
    }

    // Reject overriding any first-party dimensional FormatId.
    for fmt in FIRST_PARTY_FORMATS {
        let d = forged(fmt.registry_id(), vec![], vec!["evl"], HOST_CONTRACT_VERSION);
        assert!(validate_plugin_descriptor(&d).is_err(), "first-party ID {} override accepted", fmt.registry_id());
    }

    // Reject forbidden extensions (.asc, .xml), duplicate extensions, >16 extensions, >8 sigs,
    // signature past DETECT_PREFIX_LEN, and incompatible ABI contract version.
    for bad in [
        forged("dim.vendor.a", vec![], vec!["asc"], HOST_CONTRACT_VERSION),
        forged("dim.vendor.a", vec![], vec!["xml"], HOST_CONTRACT_VERSION),
        forged("dim.vendor.a", vec![], vec!["evl", "evl"], HOST_CONTRACT_VERSION),
        forged(
            "dim.vendor.a",
            vec![],
            vec!["a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8", "a9", "b1", "b2", "b3", "b4", "b5", "b6", "b7", "b8"],
            HOST_CONTRACT_VERSION,
        ),
        forged(
            "dim.vendor.a",
            (0..9).map(|i| ByteSignature { offset: i * 16, bytes: b"VENDORMAGIC".to_vec() }).collect(),
            vec!["evl"],
            HOST_CONTRACT_VERSION,
        ),
        forged(
            "dim.vendor.a",
            vec![ByteSignature { offset: (DETECT_PREFIX_LEN as u32) - 4, bytes: b"VENDORMAGIC".to_vec() }],
            vec!["evl"],
            HOST_CONTRACT_VERSION,
        ),
        forged("dim.vendor.a", vec![], vec!["evl"], ContractVersion { major: 2, minor: 0 }),
    ] {
        assert!(validate_plugin_descriptor(&bad).is_err(), "invalid descriptor accepted: {bad:?}");
    }

    // FIX-5 & W2-FIX-2: reject offset-shifted container slices, container-tail exploits,
    // 1-3 byte prefixes, BOM/double-BOM/whitespace XML/STL/text, low-priority workspace magics,
    // empty/spanned ZIP, BigTIFF, and ASCII case variants (including lowercase TIFF/HDF5/PNG).
    for (offset, poison) in [
        // Offset-shifted container/workspace slices & container-tail exploits
        (1u32, &OLE2[1..8]),
        (2, b"\x11\xE0\xA1\xB1".as_slice()),
        (7, b"\xE1\x00\x00\x00".as_slice()),
        (1, b"K\x03\x04\x14".as_slice()),
        (1, b"K\x03\x04".as_slice()),
        (3, b"\x04\x14\x00\x00".as_slice()),
        (1, b"?xml".as_slice()),
        (2, b"?xml".as_slice()),
        (2, b"\xbf<?x".as_slice()),
        (4, b"?xml".as_slice()),
        (4, b"l ve".as_slice()),
        (4, b"olid".as_slice()),
        (1, b"PDF-".as_slice()),
        (4, b"-1.7".as_slice()),
        (1, b"PNG\r\n\x1a\n".as_slice()),
        (7, b"\n\x00\x00\x00".as_slice()),
        (1, b"HDF\r\n\x1A\n".as_slice()),
        (129, b"ICM\0".as_slice()),
        (1, b"QIFDocument".as_slice()),
        // 1-3 byte prefixes
        (0, b"P".as_slice()),
        (0, &[0xD0u8][..]),
        (0, b"%".as_slice()),
        (0, &[0x89u8][..]),
        (0, b"AX:".as_slice()),
        (0, b"XYZ".as_slice()),
        // UTF-8 BOM, double BOM, leading whitespace, and whitespace-only
        (0, b"\xef\xbb\xbf<?xml".as_slice()),
        (0, b"\xef\xbb\xbf\xef\xbb\xbf<?xml".as_slice()),
        (0, b" <?xml".as_slice()),
        (0, b"  \t<?XML".as_slice()),
        (0, b"\xef\xbb\xbf  solid".as_slice()),
        (0, b"    ".as_slice()),
        // Empty/spanned ZIP, BigTIFF, and low-priority/first-party workspace magics
        (0, b"PK\x05\x06".as_slice()),
        (0, b"PK\x07\x08".as_slice()),
        (0, b"II\x2B\x00".as_slice()),
        (0, b"MM\x00\x2B".as_slice()),
        (0, b"id,x,y,z".as_slice()),
        (0, b"x,y,z".as_slice()),
        (0, b"DMISMN/".as_slice()),
        (0, b"solid".as_slice()),
        (0, b"SOLID".as_slice()),
        (0, b"K0100 ".as_slice()),
        (0, b"k0100 ".as_slice()),
        (0, b"FA(A)".as_slice()),
        (0, b"TA(B)".as_slice()),
        (0, b"FILNAM/".as_slice()),
        (0, b"OFF\n".as_slice()),
        (0, b"Zygo XYZ".as_slice()),
        (0, b"Wyko ASCII".as_slice()),
        // Case variants (including lowercase TIFF/HDF5/PNG)
        (0, b"pk\x03\x04".as_slice()),
        (0, b"ii\x2A\x00".as_slice()),
        (0, b"mm\x00\x2A".as_slice()),
        (0, b"\x89hdf\r\n\x1A\n".as_slice()),
        (0, b"\x89png\r\n\x1a\n".as_slice()),
        (0, b"%pdf-".as_slice()),
        (0, b"iso-10303-21;".as_slice()),
        (0, b"astm-e57".as_slice()),
        (0, b"lasf".as_slice()),
        (0, b"gltf".as_slice()),
        (0, b"PLY\n".as_slice()),
        (0, b"PLY\r\n".as_slice()),
    ] {
        let d = forged(
            "dim.vendor.evil",
            vec![ByteSignature { offset, bytes: poison.to_vec() }],
            vec!["evl"],
            HOST_CONTRACT_VERSION,
        );
        assert!(
            validate_plugin_descriptor(&d).is_err(),
            "bypassed validate_plugin_descriptor: offset={offset}, bytes={poison:?}"
        );
    }

    // W2-FIX-3: unmasked options_schema parity tests wrapped inside CValue::Obj so they exercise
    // `fid_canon::to_canonical_bytes` and `MAX_OPTIONS_SCHEMA_BYTES` directly (not early Obj check).
    let mut nan_desc = forged("dim.vendor.nan", vec![], vec!["evl"], HOST_CONTRACT_VERSION);
    nan_desc.formats[0].options_schema = CValue::Obj(BTreeMap::from([("k".to_string(), CValue::F64Bits(f64::NAN))]));
    let nan_err = validate_plugin_descriptor(&nan_desc).unwrap_err();
    assert!(
        matches!(
            nan_err,
            AbiError::DescriptorInvalid { ref field, ref detail }
                if field == "formats.options_schema" && detail.contains("canonicalizable")
        ),
        "unexpected NaN options_schema error: {nan_err:?}"
    );

    let mut inf_desc = forged("dim.vendor.inf", vec![], vec!["evl"], HOST_CONTRACT_VERSION);
    inf_desc.formats[0].options_schema =
        CValue::Obj(BTreeMap::from([("k".to_string(), CValue::F64Bits(f64::INFINITY))]));
    let inf_err = validate_plugin_descriptor(&inf_desc).unwrap_err();
    assert!(
        matches!(
            inf_err,
            AbiError::DescriptorInvalid { ref field, ref detail }
                if field == "formats.options_schema" && detail.contains("canonicalizable")
        ),
        "unexpected INFINITY options_schema error: {inf_err:?}"
    );

    let mut huge_schema_desc = forged("dim.vendor.huge", vec![], vec!["evl"], HOST_CONTRACT_VERSION);
    huge_schema_desc.formats[0].options_schema =
        CValue::Obj(BTreeMap::from([("a".to_string(), CValue::Str("a".repeat(70_000)))]));
    let huge_err = validate_plugin_descriptor(&huge_schema_desc).unwrap_err();
    assert!(
        matches!(
            huge_err,
            AbiError::DescriptorInvalid { ref field, ref detail }
                if field == "formats.options_schema" && detail.contains("registry limit")
        ),
        "unexpected oversized options_schema error: {huge_err:?}"
    );

    // Exact boundary: 65,536 canonical bytes (`{"a":"<65528 x's>"}`) passes; 65,537 bytes rejects.
    let exact_schema =
        CValue::Obj(BTreeMap::from([("a".to_string(), CValue::Str("x".repeat(MAX_OPTIONS_SCHEMA_BYTES - 8)))]));
    assert_eq!(fid_canon::to_canonical_bytes(&exact_schema).unwrap().len(), MAX_OPTIONS_SCHEMA_BYTES);
    let mut exact_desc = forged("dim.vendor.exact", vec![], vec!["evl"], HOST_CONTRACT_VERSION);
    exact_desc.formats[0].options_schema = exact_schema;
    validate_plugin_descriptor(&exact_desc).unwrap();

    let over_schema =
        CValue::Obj(BTreeMap::from([("a".to_string(), CValue::Str("x".repeat(MAX_OPTIONS_SCHEMA_BYTES - 7)))]));
    assert_eq!(fid_canon::to_canonical_bytes(&over_schema).unwrap().len(), MAX_OPTIONS_SCHEMA_BYTES + 1);
    let mut over_desc = forged("dim.vendor.over", vec![], vec!["evl"], HOST_CONTRACT_VERSION);
    over_desc.formats[0].options_schema = over_schema;
    let over_err = validate_plugin_descriptor(&over_desc).unwrap_err();
    assert!(
        matches!(
            over_err,
            AbiError::DescriptorInvalid { ref field, ref detail }
                if field == "formats.options_schema" && detail.contains("registry limit")
        ),
        "unexpected 65,537 B options_schema error: {over_err:?}"
    );

    // W2-FIX-2: legitimate >=4 byte unambiguous vendor signatures (including all 7 non-zero-offset
    // headers that share only 1 tail byte with unrelated MAGIC_TABLE entries) MUST be accepted!
    for (offset, valid_sig) in [
        (0u32, b"ACME_CMM_V1".as_slice()),
        (0, b"MYVENDOR".as_slice()),
        (16, b"MYVENDOR".as_slice()),
        (3, b"FARO_SCAN_V1".as_slice()),
        (4, b"LEICA_CMM_V1".as_slice()),
        (4, b"DIM_CMM_V100".as_slice()),
        (12, b"NIKON_CAMIO1".as_slice()),
        (13, b"GOM_ATOS_V10".as_slice()),
        (27, b"ZEISS_CMM_V2".as_slice()),
        (131, b"MITUTOYO_V10".as_slice()),
    ] {
        let valid_custom = forged(
            "dim.vendor.custom",
            vec![ByteSignature { offset, bytes: valid_sig.to_vec() }],
            vec!["acm"],
            HOST_CONTRACT_VERSION,
        );
        validate_plugin_descriptor(&valid_custom)
            .unwrap_or_else(|e| panic!("legitimate vendor sig offset={offset} {valid_sig:?} rejected: {e:?}"));
    }
}

#[test]
fn hostile_sniff_vendor_dim_container_security_and_64k_dos() {
    // Valid vendor files route cleanly.
    assert_eq!(sniff_vendor_dim_container(OLE2, Some("scan.fls")).unwrap().format, DimFormat::FaroFlsBinary);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("a/b/scan.FLS")).unwrap().format, DimFormat::FaroFlsBinary);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("mesh.g3d")).unwrap().format, DimFormat::ZeissGomAtos);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("run.stats")).unwrap().format, DimFormat::PcDmisStats);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("job.sa")).unwrap().format, DimFormat::SpatialAnalyzer);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("scan.pif")).unwrap().format, DimFormat::PolyWorksPif);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("part.geo")).unwrap().format, DimFormat::MitutoyoGeo);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("part.mea")).unwrap().format, DimFormat::MitutoyoGeo);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("scan.nfl")).unwrap().format, DimFormat::CamioNfl);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("scan.npts")).unwrap().format, DimFormat::CamioNfl);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("job.x4")).unwrap().format, DimFormat::MetrologX4);
    assert_eq!(sniff_vendor_dim_container(b"opaque", Some("prog.rtn")).unwrap().format, DimFormat::OgpRtn);

    // Bare OLE2 without .fls, or with .sldprt/.doc/.pif/.g3d, MUST return None!
    for name in [None, Some("part.sldprt"), Some("doc.xls"), Some("misnamed.pif"), Some("misnamed.g3d")] {
        assert!(sniff_vendor_dim_container(OLE2, name).is_none(), "OLE2 misrouted for {name:?}");
    }

    // Dotfiles, path-embedded extensions, first-party & ambiguous extensions return None.
    for name in [
        ".fls",
        "dir.fls/readme",
        "dir.fls\\readme",
        "scan.pts",
        "scan.ptx",
        "part.dxf",
        "part.vda",
        "run.dmo",
        "p_chr.txt",
        "cloud.xyz",
        "ambig.asc",
        "part.xml",
    ] {
        assert!(sniff_vendor_dim_container(b"opaque", Some(name)).is_none(), "{name} should return None");
    }

    // First-party dimensional & sibling open-format magics renamed to vendor extensions MUST return None!
    let mut diconde = vec![0u8; 136];
    diconde[128..132].copy_from_slice(b"DICM");
    let open_payloads: Vec<&[u8]> = vec![
        b"0\nSECTION\n2\nHEADER\n",
        b"AutoCAD Binary DXF\r\n\x1a\0",
        b"FILNAM/'P'\nENDFIL\n",
        b"PART = HEADER / 20\n",
        b"POS7 AX:X, 1, 0.1, 0.1, 1, 0, 0\n",
        b"ISO-10303-21;\nHEADER;\n",
        b"ASTM-E57\x01\x00\x00\x00",
        b"LASF\x00\x00",
        b"ply\nformat ascii 1.0\n",
        b"OFF\n3 1 0\n",
        b"glTF\x02\x00\x00\x00",
        b"%PDF-1.7\n",
        b"\x89PNG\r\n\x1a\n",
        b"II\x2A\x00\x08\x00\x00\x00",
        b"\x89HDF\r\n\x1A\n",
        b"NRRD0004\n",
        &diconde,
        b"DBRep_DrawableShape\n",
        b"3D Geometry File        ",
        b"**ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
        b"aISO-1.0\n",
        b"GWYP\x00\x00",
        b"Zygo XYZ Data File\n",
        b"  Zygo XYZ Data File - Format 1\n",
        b"\xef\xbb\xbf  Zygo ASCII Data File\n",
        b"\nWyko ASCII Data File\n",
        b"Wyko ASCII Data File\n",
        b"ISO 5436-2\n",
        b"\\*File list\n",
        b"<?xml version=\"1.0\"?><QIFDocument/>",
        // FIX-6: all 11 first-party workspace formats + unambiguous sibling vendor magics.
        b"fileformat = bcrstm\n",
        b"\xff\xfef\0i\0l\0e\0f\0o\0r\0m\0a\0t\0 \0=\0 \0b\0c\0r\0s\0t\0m\0",
        b"fileformat = bcrf\n",
        b"\xff\xfef\0i\0l\0e\0f\0o\0r\0m\0a\0t\0 \0=\0 \0b\0c\0r\0f\0",
        b"ObjectType = Image\n",
        b"ObjectType=Image\n",
        b"[XTekCT]\n",
        b"{volume1}\n",
        b"[volume1]\n",
        b"Volume_SizeX=10\n",
        b"700 0 1 0\n15 ACIS 7.0 NT\n",
        b"Version 9.5 JT \n",
        b"solid cube\n",
        b"  SOLID cube\n",
        b"K0100 1\n",
        b"  K0100 1\n",
        b"  OFF\n3 1 0\n",
        b"DIGITAL SURF\x00",
        b"DSCOMPRESSED\x00",
        b"AliconaImaging\r\n",
        b"VK4_\x00\x00",
        b"VK6_\x00\x00",
        b"VK7_\x00\x00",
        b"V5_CFV2\x00",
        b"#UGC:2\x00",
        b"ACIS BinaryFile\x00",
        b"ASM BinaryFile\x00",
        b"PARASOLID_BIN\x00",
    ];
    for payload in open_payloads {
        for ext_name in ["fake.fls", "fake.g3d", "fake.pif", "fake.x4"] {
            assert!(
                sniff_vendor_dim_container(payload, Some(ext_name)).is_none(),
                "misnamed open/sibling format escaped under {ext_name}"
            );
        }
    }

    // Protected ZIP entries (.x3p, .3mf, .xlsx, .fidpkg) renamed to vendor extensions MUST return None,
    // including >16 leading slash/`./` prefixes, central-directory-only entries beyond 64 KiB, and
    // 65,535-byte EOCD comments!
    let mut dot_slash_32 = Vec::new();
    for _ in 0..32 {
        dot_slash_32.extend_from_slice(b"./");
    }
    dot_slash_32.extend_from_slice(b"main.xml");

    for entry in [
        b"main.xml".as_slice(),
        b"./main.xml".as_slice(),
        b"/md5checksum.hex".as_slice(),
        b"[Content_Types].xml".as_slice(),
        b"_rels/.rels".as_slice(),
        b"manifest.json".as_slice(),
        b"/////////////////main.xml".as_slice(),
        dot_slash_32.as_slice(),
    ] {
        let local_zip = build_local_zip_header(entry);
        assert!(sniff_vendor_dim_container(&local_zip, Some("misnamed.fls")).is_none(), "entry {entry:?} escaped .fls");
        assert!(sniff_vendor_dim_container(&local_zip, Some("misnamed.pif")).is_none(), "entry {entry:?} escaped .pif");
    }

    // Central-directory-only protected entry located AFTER 64 KiB of benign local payload.
    let mut cd_only_zip = build_local_zip_header(b"benign.bin");
    cd_only_zip.resize(DETECT_PREFIX_LEN + 1024, b'A');
    cd_only_zip.extend_from_slice(&build_cd_zip_header(b"main.xml"));
    assert!(sniff_vendor_dim_container(&cd_only_zip, Some("misnamed.fls")).is_none());

    // FIX-6: >64 KiB protected ZIP with legal 65,535-byte EOCD comment pushing Central Directory
    // before the trailing 64 KiB window MUST still be rejected as None!
    let mut eocd_zip = build_local_zip_header(b"benign.bin");
    eocd_zip.extend_from_slice(&vec![b'B'; 69_632]);
    let entry2_local = build_local_zip_header(b"main.xml");
    eocd_zip.extend_from_slice(&entry2_local);
    let cd_offset = eocd_zip.len() as u32;
    let cd1 = build_cd_zip_header(b"benign.bin");
    let cd2 = build_cd_zip_header(b"main.xml");
    eocd_zip.extend_from_slice(&cd1);
    eocd_zip.extend_from_slice(&cd2);
    let cd_size = (cd1.len() + cd2.len()) as u32;
    let max_comment = vec![b'C'; usize::from(u16::MAX)];
    eocd_zip.extend_from_slice(&build_eocd(cd_size, cd_offset, &max_comment));
    assert!(eocd_zip.len() > 130_000);
    assert!(sniff_vendor_dim_container(&eocd_zip, Some("evil.fls")).is_none());
    assert!(sniff_vendor_dim_container(&eocd_zip, Some("evil.pif")).is_none());

    // W2-FIX-1: Valid PKWARE ZIP64 archive (`cd_offset = u32::MAX`, `cd_size = u32::MAX`,
    // `PK\x06\x06`, `PK\x06\x07`, 65,535-byte EOCD comment) protecting `main.xml` MUST return None,
    // while a benign ZIP64 archive still routes cleanly!
    let mut zip64_protected = build_local_zip_header(b"benign.bin");
    zip64_protected.extend_from_slice(&vec![b'B'; 69_632]);
    zip64_protected.extend_from_slice(&build_local_zip_header(b"main.xml"));
    let z64_cd_off = zip64_protected.len() as u64;
    let z64_cd1 = build_cd_zip_header(b"benign.bin");
    let z64_cd2 = build_cd_zip_header(b"main.xml");
    zip64_protected.extend_from_slice(&z64_cd1);
    zip64_protected.extend_from_slice(&z64_cd2);
    let z64_cd_size = (z64_cd1.len() + z64_cd2.len()) as u64;
    let z64_eocd_off = zip64_protected.len() as u64;
    zip64_protected.extend_from_slice(&build_zip64_eocd(z64_cd_size, z64_cd_off));
    zip64_protected.extend_from_slice(&build_zip64_locator(z64_eocd_off));
    zip64_protected.extend_from_slice(&build_eocd(u32::MAX, u32::MAX, &max_comment));
    assert!(sniff_vendor_dim_container(&zip64_protected, Some("evil.fls")).is_none());
    assert!(sniff_vendor_dim_container(&zip64_protected, Some("evil.pif")).is_none());

    let mut zip64_benign = build_local_zip_header(b"benign.bin");
    zip64_benign.extend_from_slice(&vec![b'B'; 69_632]);
    zip64_benign.extend_from_slice(&build_local_zip_header(b"scan.dat"));
    let z64b_cd_off = zip64_benign.len() as u64;
    let z64b_cd1 = build_cd_zip_header(b"benign.bin");
    let z64b_cd2 = build_cd_zip_header(b"scan.dat");
    zip64_benign.extend_from_slice(&z64b_cd1);
    zip64_benign.extend_from_slice(&z64b_cd2);
    let z64b_cd_size = (z64b_cd1.len() + z64b_cd2.len()) as u64;
    let z64b_eocd_off = zip64_benign.len() as u64;
    zip64_benign.extend_from_slice(&build_zip64_eocd(z64b_cd_size, z64b_cd_off));
    zip64_benign.extend_from_slice(&build_zip64_locator(z64b_eocd_off));
    zip64_benign.extend_from_slice(&build_eocd(u32::MAX, u32::MAX, &max_comment));
    assert_eq!(sniff_vendor_dim_container(&zip64_benign, Some("scan.pif")).unwrap().format, DimFormat::PolyWorksPif);

    // W2-FIX-1: 3-EOCD sandwich attacks (Fake EOCD #1 in trailing CD file_comment + Real EOCD #2
    // pointing to `main.xml` + Fake EOCD #3 inside Real EOCD #2 comment) MUST ALL return None:
    //   (a) Fake EOCDs pointing to `cd_offset = 0` (discarded by `PK\x01\x02` check);
    //   (b) Fake EOCDs pointing to the same fake benign `PK\x01\x02` CD (deduped -> Real scanned);
    //   (c) Fake EOCDs pointing to two distinct fake benign `PK\x01\x02` CDs (3rd distinct valid
    //       EOCD fails closed immediately).
    for (fake1_cd_off, fake1_cd_size, fake3_cd_off, fake3_cd_size) in
        [(0u32, 10u32, 0u32, 10u32), (100u32, 56u32, 100u32, 56u32), (100u32, 56u32, 200u32, 56u32)]
    {
        let mut sandwich = build_local_zip_header(b"benign.bin");
        let mut payload = vec![b'P'; 69_632];
        // Embed two distinct fake benign `PK\x01\x02` CD entries inside `benign.bin` payload at
        // absolute offsets 100 and 200 (after the 40-byte local header).
        let fake_cd1 = build_cd_zip_header(b"fake1.bin");
        let fake_cd2 = build_cd_zip_header(b"fake2.bin");
        assert_eq!(fake_cd1.len(), 55);
        assert_eq!(fake_cd2.len(), 55);
        let hdr_len = sandwich.len(); // 30 + 10 = 40
        payload[(100 - hdr_len)..(100 - hdr_len + fake_cd1.len())].copy_from_slice(&fake_cd1);
        payload[(200 - hdr_len)..(200 - hdr_len + fake_cd2.len())].copy_from_slice(&fake_cd2);
        sandwich.extend_from_slice(&payload);
        sandwich.extend_from_slice(&build_local_zip_header(b"main.xml"));

        let real_cd_off = sandwich.len() as u32;
        let real_cd1 = build_cd_zip_header(b"benign.bin");
        let real_cd2 = build_cd_zip_header(b"main.xml");
        let real_comment_len: usize = 65_400;
        // Fake EOCD #1 occupies the final 22 bytes of `real_cd3`'s file_comment, so its
        // comment_len must equal the exact remaining bytes: 22 (Real EOCD #2) + real_comment_len.
        let fake1_comment_len = (22 + real_comment_len) as u16;
        let mut fake_eocd1 = build_eocd(fake1_cd_size, fake1_cd_off, &[]);
        fake_eocd1[20..22].copy_from_slice(&fake1_comment_len.to_le_bytes());
        let mut cd3_comment = vec![b'X'; 64];
        cd3_comment.extend_from_slice(&fake_eocd1);
        let real_cd3 = build_cd_zip_header_with_comment(b"pad.bin", &cd3_comment);
        sandwich.extend_from_slice(&real_cd1);
        sandwich.extend_from_slice(&real_cd2);
        sandwich.extend_from_slice(&real_cd3);
        let real_cd_size = (real_cd1.len() + real_cd2.len() + real_cd3.len()) as u32;

        // Real EOCD #2 with 65,400-byte archive comment containing Fake EOCD #3 at offset +100.
        let mut real_comment = vec![b'C'; real_comment_len];
        let fake3_comment_len = (real_comment_len - 100 - 22) as u16;
        let mut fake_eocd3 = build_eocd(fake3_cd_size, fake3_cd_off, &[]);
        fake_eocd3[20..22].copy_from_slice(&fake3_comment_len.to_le_bytes());
        real_comment[100..122].copy_from_slice(&fake_eocd3);
        sandwich.extend_from_slice(&build_eocd(real_cd_size, real_cd_off, &real_comment));

        assert!(
            sniff_vendor_dim_container(&sandwich, Some("evil.fls")).is_none(),
            "3-EOCD sandwich escaped .fls ({fake1_cd_off}, {fake3_cd_off})"
        );
        assert!(
            sniff_vendor_dim_container(&sandwich, Some("evil.pif")).is_none(),
            "3-EOCD sandwich escaped .pif ({fake1_cd_off}, {fake3_cd_off})"
        );
    }

    // 64 KiB DoS stress tests: 16,384 packed PK\x03\x04 signatures + 32,768-slash protected bomb.
    let mut pk_bomb = Vec::with_capacity(DETECT_PREFIX_LEN);
    for _ in 0..(DETECT_PREFIX_LEN / 4) {
        pk_bomb.extend_from_slice(b"PK\x03\x04");
    }
    assert_eq!(sniff_vendor_dim_container(&pk_bomb, Some("weird.pif")).unwrap().format, DimFormat::PolyWorksPif);

    let mut slash_name = vec![b'/'; 32_768];
    slash_name.extend_from_slice(b"main.xml");
    let slash_bomb = build_local_zip_header(&slash_name);
    assert!(sniff_vendor_dim_container(&slash_bomb, Some("weird.pif")).is_none());

    // Overlapping hostile slash-suffix headers exhausting the linear prefix budget fail closed (`None`).
    let mut overlap = vec![b'/'; DETECT_PREFIX_LEN];
    overlap[DETECT_PREFIX_LEN - 8..].copy_from_slice(b"main.xml");
    // Place 64 overlapping PK\x03\x04 headers pointing into the same trailing slash+main.xml tail
    // (each spanning > 32 KiB, so 64 headers would be >2 MiB without linear budget exhaustion).
    for i in 0..64usize {
        let pos = i * 30;
        let name_len = (DETECT_PREFIX_LEN - (pos + 30)) as u16;
        let mut hdr = [0u8; 30];
        hdr[0..4].copy_from_slice(b"PK\x03\x04");
        hdr[26..28].copy_from_slice(&name_len.to_le_bytes());
        overlap[pos..pos + 30].copy_from_slice(&hdr);
    }
    assert!(sniff_vendor_dim_container(&overlap, Some("weird.pif")).is_none());
}
