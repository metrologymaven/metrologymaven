//! Cross-crate `fid-io-reg::Registry` coexistence, atomic registration, and anti-poisoning
//! tests (`T1-D5B-06`, `T3-14`, Explorer 3 §5.1).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::gltf::{
    glb_format_id, gltf_format_id, register_glb, register_gltf, register_gltf_and_glb, write_glb_bytes,
    write_gltf_bytes, GltfExportOptions,
};
use fid_io_mesh::obj::register_obj;
use fid_io_mesh::off::{off_format_id, register_off, write_off_bytes, OffExportOptions};
use fid_io_mesh::ply::register_ply;
use fid_io_mesh::register_gltf_and_off;
use fid_io_mesh::stl::register_stl;
use fid_io_mesh::tmf;
use fid_io_reg::detect::{
    DetectError, FormatDescriptor, Matcher, Origin, Phase, Registry, Signature, VersionRange, MAX_DESCRIPTORS,
};
use fid_io_reg::report::FormatId;
use fid_io_reg::roots::Direction;
use fid_io_reg::IoError;
use std::collections::BTreeMap;

fn empty_schema() -> CValue {
    CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("object".to_string()))]))
}

fn add_sim(reg: &mut Registry, id: &str, phase: u8, origin: Origin, exts: &[&str], sigs: Vec<Signature>) {
    let desc = FormatDescriptor::new(
        FormatId::new(id).unwrap(),
        VersionRange::new("1.0", "1.0").unwrap(),
        sigs,
        exts.iter().map(|s| (*s).to_string()).collect(),
        empty_schema(),
        Phase::new(phase).unwrap(),
        origin,
        Direction::Import,
    )
    .unwrap();
    reg.register(desc).unwrap();
}

/// Builds a unified `Registry` containing ALL `fid-io-mesh` formats (`mesh-stl`, `mesh-ply`,
/// `mesh-obj`, `mesh-3mf`, `mesh-glb`, `mesh-gltf`, `mesh-off`) plus simulated sibling
/// descriptors from every workspace I/O crate (`fid-io-ct`, `fid-io-cad-ext`,
/// `fid-io-surface`, `fid-io-vendor-dim`, `fid-qif`, `fid-io-res`, `fid-io-draw`, `fid-mig`).
fn unified_workspace_registry() -> Registry {
    let mut reg = Registry::new();

    // All fid-io-mesh formats (including new PR 4 formats).
    register_stl(&mut reg).unwrap();
    register_ply(&mut reg).unwrap();
    register_obj(&mut reg).unwrap();
    tmf::register(&mut reg).unwrap();
    register_gltf_and_off(&mut reg).unwrap();

    // fid-io-ct siblings.
    add_sim(
        &mut reg,
        "ct-nrrd",
        2,
        Origin::FirstParty,
        &["nhdr", "nrrd"],
        vec![Signature::new(0, Matcher::Bytes(b"NRRD000".to_vec()), 95).unwrap()],
    );
    add_sim(
        &mut reg,
        "ct-diconde",
        2,
        Origin::FirstParty,
        &["dcm", "diconde"],
        vec![Signature::new(128, Matcher::Bytes(b"DICM".to_vec()), 95).unwrap()],
    );
    add_sim(
        &mut reg,
        "ct-metaimage",
        2,
        Origin::FirstParty,
        &["mha", "mhd"],
        vec![Signature::new(0, Matcher::Contains { needle: b"ObjectType = Image".to_vec(), window: 256 }, 90).unwrap()],
    );
    add_sim(
        &mut reg,
        "ct-xtekct",
        2,
        Origin::FirstParty,
        &["xtekct"],
        vec![Signature::new(0, Matcher::Contains { needle: b"[XTekCT]".to_vec(), window: 256 }, 90).unwrap()],
    );
    add_sim(
        &mut reg,
        "ct-vgi",
        2,
        Origin::FirstParty,
        &["vgi"],
        vec![Signature::new(0, Matcher::Contains { needle: b"{volume1}".to_vec(), window: 256 }, 90).unwrap()],
    );
    add_sim(
        &mut reg,
        "ct-zeiss-pcr",
        2,
        Origin::FirstParty,
        &["pcr"],
        vec![Signature::new(0, Matcher::Contains { needle: b"Volume_SizeX".to_vec(), window: 512 }, 85).unwrap()],
    );
    add_sim(
        &mut reg,
        "ct-tiff-stack",
        2,
        Origin::FirstParty,
        &["tif", "tiff"],
        vec![Signature::new(0, Matcher::Bytes(b"II\x2A\x00".to_vec()), 80).unwrap()],
    );

    // fid-io-cad-ext siblings.
    add_sim(
        &mut reg,
        "cad-occt-brep",
        2,
        Origin::FirstParty,
        &["brep", "brp"],
        vec![Signature::new(0, Matcher::Bytes(b"DBRep_DrawableShape".to_vec()), 95).unwrap()],
    );
    add_sim(
        &mut reg,
        "cad-jt",
        2,
        Origin::FirstParty,
        &["jt"],
        vec![Signature::new(0, Matcher::Contains { needle: b" JT ".to_vec(), window: 64 }, 90).unwrap()],
    );
    add_sim(
        &mut reg,
        "cad-acis-sat",
        2,
        Origin::FirstParty,
        &["sat"],
        vec![Signature::new(0, Matcher::Contains { needle: b"ACIS".to_vec(), window: 256 }, 85).unwrap()],
    );
    add_sim(
        &mut reg,
        "cad-ole2-vendor",
        2,
        Origin::Plugin,
        &["sldprt"],
        vec![Signature::new(0, Matcher::Bytes(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".to_vec()), 50).unwrap()],
    );

    // fid-io-surface siblings (PR 2).
    add_sim(
        &mut reg,
        "surface.sdf.ascii",
        3,
        Origin::FirstParty,
        &["sdf"],
        vec![Signature::new(0, Matcher::Bytes(b"aISO-1.0".to_vec()), 95).unwrap()],
    );
    add_sim(
        &mut reg,
        "surface.gwy",
        3,
        Origin::FirstParty,
        &["gwy"],
        vec![Signature::new(0, Matcher::Bytes(b"GWYP".to_vec()), 95).unwrap()],
    );
    add_sim(
        &mut reg,
        "surface.bcr",
        3,
        Origin::FirstParty,
        &["bcr"],
        vec![Signature::new(0, Matcher::Contains { needle: b"bcrstm".to_vec(), window: 128 }, 90).unwrap()],
    );
    add_sim(&mut reg, "surface.x3p", 3, Origin::FirstParty, &["x3p"], vec![]);

    // fid-io-vendor-dim siblings (PR 3).
    add_sim(
        &mut reg,
        "dim.dxf",
        2,
        Origin::FirstParty,
        &["dxf"],
        vec![
            Signature::new(0, Matcher::Bytes(b"AutoCAD Binary DXF\r\n\x1a\0".to_vec()), 95).unwrap(),
            Signature::new(0, Matcher::Bytes(b"0\nSECTION\n".to_vec()), 94).unwrap(),
            Signature::new(0, Matcher::Contains { needle: b"0\nSECTION\n".to_vec(), window: 512 }, 93).unwrap(),
        ],
    );
    add_sim(
        &mut reg,
        "dim.dmis.dmo",
        2,
        Origin::FirstParty,
        &["dmo"],
        vec![
            Signature::new(0, Matcher::Bytes(b"FILNAM/".to_vec()), 94).unwrap(),
            Signature::new(0, Matcher::Contains { needle: b"\nFILNAM/".to_vec(), window: 512 }, 92).unwrap(),
        ],
    );
    add_sim(
        &mut reg,
        "dim.vda-fs",
        2,
        Origin::FirstParty,
        &["vda"],
        vec![Signature::new(0, Matcher::Contains { needle: b"= HEADER /".to_vec(), window: 72 }, 91).unwrap()],
    );
    add_sim(&mut reg, "dim.ptx", 2, Origin::FirstParty, &["ptx"], vec![]);
    add_sim(&mut reg, "dim.pts", 2, Origin::FirstParty, &["pts"], vec![]);
    add_sim(&mut reg, "dim.zeiss.calypso-table", 2, Origin::FirstParty, &["txt"], vec![]);

    // fid-qif, fid-io-res, fid-io-draw, fid-mig siblings.
    add_sim(&mut reg, "qif-json", 1, Origin::FirstParty, &["json"], vec![]);
    add_sim(
        &mut reg,
        "results-aqdef",
        1,
        Origin::FirstParty,
        &["dfq"],
        vec![Signature::new(0, Matcher::Bytes(b"K0100 ".to_vec()), 8).unwrap()],
    );
    add_sim(
        &mut reg,
        "xlsx-workbook",
        1,
        Origin::FirstParty,
        &["xlsx"],
        vec![Signature::new(0, Matcher::Bytes(b"PK\x03\x04".to_vec()), 1).unwrap()],
    );
    add_sim(
        &mut reg,
        "pdf-drawing",
        1,
        Origin::FirstParty,
        &["pdf"],
        vec![Signature::new(0, Matcher::Bytes(b"%PDF-".to_vec()), 50).unwrap()],
    );
    add_sim(
        &mut reg,
        "csv-points",
        1,
        Origin::FirstParty,
        &["csv"],
        vec![Signature::new(0, Matcher::Bytes(b"id,x,y,z".to_vec()), 10).unwrap()],
    );

    reg
}

#[test]
fn t1_d5b_06_and_t3_14_unified_registry_zero_collisions_and_priority_invariants() {
    // Hard lock: fid_io_mesh::command_defs() remains strictly 3 commands!
    assert_eq!(fid_io_mesh::command_defs().unwrap().len(), 3);

    let reg = unified_workspace_registry();
    let glb_id = glb_format_id().unwrap();
    let gltf_id = gltf_format_id().unwrap();
    let off_id = off_format_id().unwrap();

    // 1. mesh-glb (95) beats StlBinarySize (90) on exact 134-byte GLB whose bytes[80..84] == 1u32!
    let mut glb_134 = vec![b' '; 134];
    glb_134[0..4].copy_from_slice(b"glTF");
    glb_134[4..8].copy_from_slice(&2u32.to_le_bytes());
    glb_134[8..12].copy_from_slice(&134u32.to_le_bytes());
    glb_134[80..84].copy_from_slice(&1u32.to_le_bytes()); // Triggers StlBinarySize (84 + 50 * 1 == 134)!
    assert_eq!(reg.detect(&glb_134, 134, Some("part.glb"), None).unwrap(), glb_id);

    // 2. mesh-glb (95) beats all sibling Contains matchers (ACIS, JT, bcrstm, = HEADER /, 0\nSECTION\n).
    let mut hostile_glb = b"glTF\x02\x00\x00\x00\x80\x00\x00\x00\x6C\x00\x00\x00JSON".to_vec();
    hostile_glb.extend_from_slice(
        b"{\"asset\":{\"version\":\"2.0\",\"generator\":\"ACIS JT  bcrstm = HEADER / 0\nSECTION\n\"}}",
    );
    assert_eq!(reg.detect(&hostile_glb, hostile_glb.len() as u64, Some("part.glb"), None).unwrap(), glb_id);

    // 3. Misnamed GLB (.gltf or .stl) fails closed with DetectError::Mismatch!
    assert!(matches!(
        reg.detect(&glb_134, 134, Some("misnamed.gltf"), None),
        Err(DetectError::Mismatch { ref detected, .. }) if *detected == glb_id
    ));
    assert!(matches!(
        reg.detect(&glb_134, 134, Some("misnamed.stl"), None),
        Err(DetectError::Mismatch { ref detected, .. }) if *detected == glb_id
    ));

    // 4. Polyglot glTF at 0 + DICM at 128 fails closed as Ambiguous (both 95)!
    let mut polyglot = vec![0u8; 140];
    polyglot[0..4].copy_from_slice(b"glTF");
    polyglot[128..132].copy_from_slice(b"DICM");
    assert!(matches!(reg.detect(&polyglot, 140, None, None), Err(DetectError::Ambiguous { priority: 95, .. })));

    // 5. mesh-gltf (`[]` signatures): ZERO JSON `{` poisoning!
    let generic_json = br#"{"asset":{"version":"2.0"},"hello":"world"}"#;
    assert!(matches!(
        reg.detect(generic_json, generic_json.len() as u64, Some("data.json"), None),
        Err(DetectError::Unknown)
    ));
    assert!(matches!(
        reg.detect(generic_json, generic_json.len() as u64, Some("part.gltf"), None),
        Err(DetectError::Unknown)
    ));
    assert_eq!(
        reg.detect(generic_json, generic_json.len() as u64, Some("part.gltf"), Some(&gltf_id)).unwrap(),
        gltf_id
    );
    // ct-vgi `{volume1}` is NOT hijacked by mesh-gltf!
    let vgi = b"{volume1}\nfile = raw.vol\n";
    assert_eq!(reg.detect(vgi, vgi.len() as u64, Some("scan.vgi"), None).unwrap().as_str(), "ct-vgi");

    // 6. Exported glTF JSON & GLB & OFF cleanly obey detection expectations (zero sibling Contains hits!).
    let mesh = Mesh::from_points(
        FrameRef::from_bytes([0u8; 16]),
        &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        &[[0, 1, 2]],
    )
    .unwrap();
    let (exp_gltf, _) = write_gltf_bytes(&mesh, &GltfExportOptions::default()).unwrap();
    assert!(matches!(reg.detect(&exp_gltf, exp_gltf.len() as u64, Some("out.gltf"), None), Err(DetectError::Unknown)));
    let (exp_glb, _) = write_glb_bytes(&mesh, &GltfExportOptions::default()).unwrap();
    assert_eq!(reg.detect(&exp_glb, exp_glb.len() as u64, Some("out.glb"), None).unwrap(), glb_id);
    let (exp_off, _) = write_off_bytes(&mesh, &OffExportOptions::default()).unwrap();
    assert_eq!(reg.detect(&exp_off, exp_off.len() as u64, Some("out.off"), None).unwrap(), off_id);

    // 7. mesh-off (94): auto-detects all 8 line-terminated magics, beats hostile comments & StlBinarySize, NEVER poisons text!
    for prefix in [
        b"OFF\n".as_slice(),
        b"OFF\r\n".as_slice(),
        b"COFF\n".as_slice(),
        b"COFF\r\n".as_slice(),
        b"NOFF\n".as_slice(),
        b"NOFF\r\n".as_slice(),
        b"STOFF\n".as_slice(),
        b"STOFF\r\n".as_slice(),
    ] {
        let mut buf = prefix.to_vec();
        buf.extend_from_slice(b"# JT export bcrstm = HEADER / 0\nSECTION\n3 1 0\n");
        assert_eq!(reg.detect(&buf, buf.len() as u64, Some("part.off"), None).unwrap(), off_id);
    }
    // Beats StlBinarySize (90) on 134-byte OFF buffer with bytes[80..84] == 1u32.
    let mut off_134 = vec![b' '; 134];
    off_134[0..4].copy_from_slice(b"OFF\n");
    off_134[80..84].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(reg.detect(&off_134, 134, Some("part.off"), None).unwrap(), off_id);

    // NEVER poisons text files starting with OFFICE, OFFSET, OFFLINE, "OFF mode: enabled\n", or single-line "OFF 3 1 0\n"!
    for benign_txt in [
        b"OFFICE\n1 2 3\n".as_slice(),
        b"OFFSET 1\n".as_slice(),
        b"OFFLINE status\n".as_slice(),
        b"OFF mode: enabled\n".as_slice(),
        b"OFF 3 1 0\n".as_slice(),
    ] {
        assert!(
            matches!(
                reg.detect(benign_txt, benign_txt.len() as u64, Some("report.txt"), None),
                Err(DetectError::Unknown)
            ),
            "must not poison {:?}",
            String::from_utf8_lossy(benign_txt)
        );
    }
    // Named dispatch on single-line OFF succeeds cleanly.
    assert_eq!(reg.detect(b"OFF 3 1 0\n", 10, Some("single.off"), Some(&off_id)).unwrap(), off_id);

    // Sibling DMIS FILNAM/ still detects deterministically alongside glTF & OFF.
    assert_eq!(reg.detect(b"FILNAM/'PART'\n", 14, Some("part.dmo"), None).unwrap().as_str(), "dim.dmis.dmo");
}

#[test]
fn atomic_registration_duplicate_and_capacity_leave_registry_untouched() {
    // 1. Pre-existing duplicate descriptor -> fails with FormatDuplicate, ZERO partial inserts!
    let mut reg = Registry::new();
    register_off(&mut reg).unwrap();
    let before = reg.len();
    assert_eq!(register_gltf_and_off(&mut reg), Err(IoError::FormatDuplicate));
    assert_eq!(reg.len(), before);
    assert!(reg.get(&glb_format_id().unwrap(), Direction::Import).is_none());
    assert!(reg.get(&gltf_format_id().unwrap(), Direction::Import).is_none());

    // Partial duplicate inside register_gltf_and_glb leaves glb untouched too.
    let mut reg2 = Registry::new();
    register_gltf(&mut reg2).unwrap();
    let before2 = reg2.len();
    assert_eq!(register_gltf_and_glb(&mut reg2), Err(IoError::FormatDuplicate));
    assert_eq!(reg2.len(), before2);
    assert!(reg2.get(&glb_format_id().unwrap(), Direction::Import).is_none());

    // 2. Capacity guard: registry at MAX_DESCRIPTORS - 1 rejects 2-descriptor & 6-descriptor batches atomically!
    let mut full = Registry::new();
    for i in 0..(MAX_DESCRIPTORS - 1) {
        let dir = if i % 2 == 0 { Direction::Import } else { Direction::Export };
        let desc = FormatDescriptor::new(
            FormatId::new(&format!("sim-fmt-{i}")).unwrap(),
            VersionRange::new("1.0", "1.0").unwrap(),
            Vec::new(),
            Vec::new(),
            empty_schema(),
            Phase::new(1).unwrap(),
            Origin::FirstParty,
            dir,
        )
        .unwrap();
        full.register(desc).unwrap();
    }
    assert_eq!(full.len(), MAX_DESCRIPTORS - 1);
    assert!(matches!(register_glb(&mut full), Err(IoError::Malformed { reason: "registry is full", .. })));
    assert_eq!(full.len(), MAX_DESCRIPTORS - 1);
    assert!(matches!(register_gltf(&mut full), Err(IoError::Malformed { reason: "registry is full", .. })));
    assert_eq!(full.len(), MAX_DESCRIPTORS - 1);
    assert!(matches!(register_off(&mut full), Err(IoError::Malformed { reason: "registry is full", .. })));
    assert_eq!(full.len(), MAX_DESCRIPTORS - 1);
    assert!(matches!(register_gltf_and_off(&mut full), Err(IoError::Malformed { reason: "registry is full", .. })));
    assert_eq!(full.len(), MAX_DESCRIPTORS - 1);
}
