#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use core::f64::consts::PI;

use common::*;
use fid_io_reg::UntrustedText;
use fid_io_surface::sdf::{write_sdf_binary_f64, SdfOrigin};
use fid_io_surface::{decode_surface, HeightSign, Profile1D, RowOrder, SurfaceBridgeError, SurfaceFormat, SurfaceMap};
use fid_surf::{
    ArealDetrend, ArealOptions, InterpretationStatus, ProfileDetrend, ProfileOptions, ISO_21920_2_CITATION,
    ISO_25178_2_CITATION,
};
use fid_types::{Determinism, SideEffect};

const HEIGHT_TOL_M: f64 = 1e-14; // 0.01 pm
const DIMLESS_TOL: f64 = 1e-12;

/// RFC 1321 MD5 helper for building clean-room verified `.x3p` test containers.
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

fn build_x3p(revision: &str, nx: usize, ny: usize, dx: f64, dy: f64, heights_top_first: &[f64]) -> Vec<u8> {
    // ISO 25178-72:2017/DAM1 stores bottom row first; flip so decoded TopFirst equals heights_top_first.
    let mut bin = Vec::with_capacity(nx * ny * 8);
    if revision.contains("DAM1") {
        for iy in (0..ny).rev() {
            for ix in 0..nx {
                bin.extend(heights_top_first[iy * nx + ix].to_le_bytes());
            }
        }
    } else {
        for &z in heights_top_first {
            bin.extend(z.to_le_bytes());
        }
    }
    let data_md5 = md5_hex(&bin).to_uppercase();
    let main_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <p:ISO5436_2 xmlns:p=\"http://www.opengps.eu/2008/ISO5436_2\">\
         <Record1><Revision>{revision}</Revision><FeatureType>SUR</FeatureType><Axes>\
         <CX><AxisType>I</AxisType><DataType>D</DataType><Increment>{dx}</Increment><Offset>0</Offset></CX>\
         <CY><AxisType>I</AxisType><DataType>D</DataType><Increment>{dy}</Increment><Offset>0</Offset></CY>\
         <CZ><AxisType>A</AxisType><DataType>D</DataType><Increment>1</Increment><Offset>0</Offset></CZ>\
         </Axes></Record1>\
         <Record2><Date>2026-12-27T00:00:00</Date><Creator>Lab</Creator></Record2>\
         <Record3><MatrixDimension><SizeX>{nx}</SizeX><SizeY>{ny}</SizeY><SizeZ>1</SizeZ></MatrixDimension>\
         <DataLink><PointDataLink>bindata/data.bin</PointDataLink><MD5ChecksumPointData>{data_md5}</MD5ChecksumPointData></DataLink>\
         </Record3>\
         <Record4><ChecksumFile>md5checksum.hex</ChecksumFile></Record4></p:ISO5436_2>"
    );
    let checksum = format!("{} *main.xml\n", md5_hex(main_xml.as_bytes()));
    build_stored_zip(&[
        ("main.xml", main_xml.as_bytes()),
        ("bindata/data.bin", &bin),
        ("md5checksum.hex", checksum.as_bytes()),
    ])
}

#[test]
fn end_to_end_verified_x3p_and_sdf_match_o_surf_2d_oracle() {
    let nx = 64usize;
    let ny = 64usize;
    let dx = 1e-6;
    let dy = 1e-6;
    let amp = 5e-6;

    let mut heights = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        let cy = (2.0 * PI * (iy as f64) / (ny as f64)).cos();
        for ix in 0..nx {
            let sx = (2.0 * PI * (ix as f64) / (nx as f64)).sin();
            heights.push(amp * sx * cy);
        }
    }

    let factor = 2.0 / ((nx as f64) * (PI / (nx as f64)).tan());
    let exp_sa = amp * factor * factor;
    let exp_sq = amp * 0.5;

    // 1) Verified ISO 25178-72:2017/DAM1 `.x3p` (TopFirst, Stated, zero unverified.*).
    let x3p_bytes = build_x3p("ISO25178-72:2017/DAM1", nx, ny, dx, dy, &heights);
    let m_x3p = map(decode(&x3p_bytes, "oracle.x3p").unwrap());
    assert_eq!(m_x3p.row_order, RowOrder::TopFirst);
    assert_eq!(m_x3p.sign, HeightSign::Stated);
    assert!(!m_x3p.metadata.keys().any(|k| k.starts_with("unverified.")));

    let opts = ArealOptions::strict_no_voids(ArealDetrend::MeanPlane);
    let strict_x3p = m_x3p.evaluate_areal_strict(&opts).unwrap();
    let bridged_x3p = m_x3p.evaluate_areal_with_provenance(&opts).unwrap();
    assert!(bridged_x3p.is_verified_input());
    assert!(!bridged_x3p.sign_sensitive_params_unverified());
    assert_eq!(bridged_x3p.evaluation, strict_x3p);
    assert_eq!(bridged_x3p.kernel_digest, strict_x3p.canonical_digest);
    assert_eq!(bridged_x3p.input_digest, m_x3p.canonical_digest());
    assert_eq!(strict_x3p.interpretation, InterpretationStatus::Provisional);
    assert_eq!(strict_x3p.determinism, Determinism::D0);
    assert_eq!(strict_x3p.side_effect, SideEffect::R1);
    assert_eq!(strict_x3p.standard_citation, ISO_25178_2_CITATION);
    assert!((strict_x3p.sa_m - exp_sa).abs() <= HEIGHT_TOL_M);
    assert!((strict_x3p.sq_m - exp_sq).abs() <= HEIGHT_TOL_M);
    assert!((strict_x3p.sp_m - amp).abs() <= HEIGHT_TOL_M);
    assert!((strict_x3p.sv_m - amp).abs() <= HEIGHT_TOL_M);
    assert!((strict_x3p.sz_m - 2.0 * amp).abs() <= HEIGHT_TOL_M);
    assert!(strict_x3p.ssk.unwrap().abs() <= DIMLESS_TOL);
    assert!((strict_x3p.sku.unwrap() - 2.25).abs() <= DIMLESS_TOL);

    // 2) Verified ISO 25178-71 binary `.sdf` (`bISO-1.0`, TopFirst, Stated, no trailer).
    let origin = SdfOrigin { manufacturer: "LAB", created: "271220261200", modified: "271220261200" };
    let written = write_sdf_binary_f64(&m_x3p, &origin).unwrap();
    let m_sdf = map(decode(&written.bytes, "oracle.sdf").unwrap());
    let strict_sdf = m_sdf.evaluate_areal_strict(&opts).unwrap();
    assert_eq!(strict_sdf.canonical_digest, strict_x3p.canonical_digest);
}

#[test]
fn end_to_end_verified_smd_and_sdf_1d_match_o_surf_1d_oracle() {
    let n = 200usize;
    let amp = 5e-6;
    let dx = 1e-6;
    let z_vals: Vec<f64> = (0..n).map(|k| amp * (2.0 * PI * (k as f64) / (n as f64)).sin()).collect();

    // Build verified ISO 5436-2 `.smd` (no OFFSET -> zero unverified.* keys, HeightSign::Stated).
    let z_lines: Vec<String> = z_vals.iter().map(|z| format!("{:.17e}", z * 1e6)).collect();
    let mut body = format!(
        "ISO 5436 - 2000\0ORACLE1D\0\r\nPRF\0 0 PTB\0\r\n\
         CX\0 I {n} um\0 1.0e0 D 1.0\r\n\
         CZ\0 A {n} um\0 1.0e0 D\r\n\x03\r\n\
         DATE 27 December 2026\0\r\n\x03\r\n{}\r\n\x03\r\n",
        z_lines.join("\r\n")
    );
    let cksum = body.bytes().map(u64::from).sum::<u64>() % 65535;
    body.push_str(&format!("{cksum}\r\n\x03\r\n\x1A"));

    let p_smd = profile(decode(body.as_bytes(), "oracle.smd").unwrap());
    assert_eq!(p_smd.sign, HeightSign::Stated);
    assert!(!p_smd.metadata.keys().any(|k| k.starts_with("unverified.")));

    let opts = ProfileOptions::strict_no_voids(ProfileDetrend::MeanLine, 5);
    let strict_p = p_smd.evaluate_profile_strict(&opts).unwrap();
    let bridged_p = p_smd.evaluate_profile_with_provenance(&opts).unwrap();
    assert!(bridged_p.is_verified_input());
    assert!(!bridged_p.sign_sensitive_params_unverified());
    assert_eq!(bridged_p.evaluation, strict_p);
    assert_eq!(strict_p.standard_citation, ISO_21920_2_CITATION);
    assert_eq!(strict_p.interpretation, InterpretationStatus::Provisional);

    let exp_ra = amp * 2.0 / ((n as f64) * (PI / (n as f64)).tan());
    let exp_rq = amp / 2.0f64.sqrt();
    assert!((strict_p.ra_m - exp_ra).abs() <= HEIGHT_TOL_M);
    assert!((strict_p.rq_m - exp_rq).abs() <= HEIGHT_TOL_M);
    assert!((strict_p.rt_m - 2.0 * amp).abs() <= HEIGHT_TOL_M);
    assert!(strict_p.rsk.unwrap().abs() <= DIMLESS_TOL);
    assert!((strict_p.rku.unwrap() - 1.5).abs() <= DIMLESS_TOL);
    assert!((p_smd.dx_m - dx).abs() <= 1e-18);
}

#[test]
fn strict_fails_closed_on_not_read_sign_unverified_row_order_and_any_unverified_key() {
    let opts = ArealOptions::with_detrend(ArealDetrend::MeanHeight);
    let p_opts = ProfileOptions::with_detrend(ProfileDetrend::MeanLine);

    // 1) HeightSign::NotRead (e.g., ZygoDat or SDF with unread trailer; zero unverified.* keys).
    let mut sdf_with_trailer = Vec::new();
    sdf_with_trailer.extend(b"bISO-1.0LAB       010220261200010220261200");
    sdf_with_trailer.extend(3u16.to_le_bytes());
    sdf_with_trailer.extend(2u16.to_le_bytes());
    for v in [0.5f64, 0.25, 1.0, -1.0] {
        sdf_with_trailer.extend(v.to_le_bytes());
    }
    sdf_with_trailer.extend([0u8, 5, 0]);
    for v in [1i16, 2, 3, 4, 5, 6] {
        sdf_with_trailer.extend(v.to_le_bytes());
    }
    sdf_with_trailer.extend(b"EXTRA_TRAILER");
    let m_not_read = map(decode(&sdf_with_trailer, "trailer.sdf").unwrap());
    assert_eq!(m_not_read.sign, HeightSign::NotRead);
    assert_eq!(m_not_read.row_order, RowOrder::TopFirst);
    assert!(!m_not_read.metadata.keys().any(|k| k.starts_with("unverified.")));

    assert_eq!(m_not_read.evaluate_areal_strict(&opts).unwrap_err(), SurfaceBridgeError::UnverifiedHeightSign);
    let bridged_nr = m_not_read.evaluate_areal_with_provenance(&opts).unwrap();
    assert!(!bridged_nr.is_verified_input());
    assert!(bridged_nr.sign_sensitive_params_unverified());

    // Compare bridged_digest against an otherwise identical verified map: MUST NOT collide!
    let mut m_verified = m_not_read.clone();
    m_verified.sign = HeightSign::Stated;
    m_verified.metadata.clear();
    let mut m_nr_clean = m_not_read.clone();
    m_nr_clean.metadata.clear();
    let b_ver = m_verified.evaluate_areal_with_provenance(&opts).unwrap();
    let b_nr = m_nr_clean.evaluate_areal_with_provenance(&opts).unwrap();
    assert_eq!(b_ver.kernel_digest, b_nr.kernel_digest);
    assert_ne!(b_ver.bridged_digest, b_nr.bridged_digest);

    // 2) ALL 4 readers emitting RowOrder::FileOrderUnverified WITHOUT an `unverified.row_order` key:
    //    (a) pre-Amd1 X3P (ISO5436-2000), (b) non-ISO SDF (aBCR-1.0), (c) BCR-STM, (d) Wyko ASCII.
    let pre_amd1_x3p = build_x3p("ISO5436 \u{2013} 2000", 2, 2, 1e-6, 1e-6, &[1e-6, 2e-6, 3e-6, 4e-6]);
    let m_x3p_old = map(decode(&pre_amd1_x3p, "old.x3p").unwrap());
    assert_eq!(m_x3p_old.row_order, RowOrder::FileOrderUnverified);
    assert!(!m_x3p_old.metadata.contains_key("unverified.row_order"));
    assert_eq!(m_x3p_old.evaluate_areal_strict(&opts).unwrap_err(), SurfaceBridgeError::UnverifiedRowOrder);

    let bcr_sdf = concat!(
        "aBCR-1.0\nManufacID = LAB\nCreateDate = 010220261200\nModDate = 010220261200\n",
        "NumPoints = 2\nNumProfiles = 2\nXscale = 1e-6\nYscale = 1e-6\nZscale = 1e-6\n",
        "Zresolution = -1\nCompression = 0\nDataType = 5\nCheckType = 0\n*\n1 2\n3 4\n*\n*\n"
    );
    let m_bcr_sdf = map(decode(bcr_sdf.as_bytes(), "bcr.sdf").unwrap());
    assert_eq!(m_bcr_sdf.row_order, RowOrder::FileOrderUnverified);
    assert!(!m_bcr_sdf.metadata.contains_key("unverified.row_order"));
    assert_eq!(m_bcr_sdf.evaluate_areal_strict(&opts).unwrap_err(), SurfaceBridgeError::UnverifiedRowOrder);

    // RowOrder difference changes bridged_digest even with identical heights & empty metadata!
    let mut m_unv_row = m_verified.clone();
    m_unv_row.row_order = RowOrder::FileOrderUnverified;
    let b_row = m_unv_row.evaluate_areal_with_provenance(&opts).unwrap();
    assert!(!b_row.is_verified_input());
    assert_eq!(b_row.kernel_digest, b_ver.kernel_digest);
    assert_ne!(b_row.bridged_digest, b_ver.bridged_digest);

    // 3) Dynamic unverified.* key check (zero hardcoded blocklist!): synthetic future key MUST fail closed!
    let mut m_future = m_verified.clone();
    m_future
        .metadata
        .insert("unverified.custom_future_caveat".to_string(), UntrustedText::from_utf8_lossy(b"caveat A"));
    assert_eq!(
        m_future.evaluate_areal_strict(&opts).unwrap_err(),
        SurfaceBridgeError::UnverifiedMetadata { keys: vec!["unverified.custom_future_caveat".to_string()] }
    );

    // 4) Collision resistance across distinct UntrustedText values for the SAME unverified.* key!
    let mut m_future_b = m_verified.clone();
    m_future_b
        .metadata
        .insert("unverified.custom_future_caveat".to_string(), UntrustedText::from_utf8_lossy(b"caveat B"));
    let b_a = m_future.evaluate_areal_with_provenance(&opts).unwrap();
    let b_b = m_future_b.evaluate_areal_with_provenance(&opts).unwrap();
    assert_eq!(b_a.kernel_digest, b_b.kernel_digest);
    assert_ne!(b_a.bridged_digest, b_b.bridged_digest);
    assert_ne!(b_a.bridged_digest, b_ver.bridged_digest);

    // 5) 1D Profile strict fail-closed on HeightSign::NotRead and synthetic unverified.* key + digest separation.
    let p_base = Profile1D {
        format: SurfaceFormat::Smd,
        dx_m: 1e-6,
        x_offset_m: 0.0,
        sign: HeightSign::Stated,
        heights_m: vec![Some(1e-6), Some(-1e-6), Some(2e-6), Some(-2e-6)],
        metadata: Default::default(),
    };
    let pb_ver = p_base.evaluate_profile_with_provenance(&p_opts).unwrap();
    assert!(pb_ver.is_verified_input());
    assert!(p_base.evaluate_profile_strict(&p_opts).is_ok());

    let mut p_nr = p_base.clone();
    p_nr.sign = HeightSign::NotRead;
    assert_eq!(p_nr.evaluate_profile_strict(&p_opts).unwrap_err(), SurfaceBridgeError::UnverifiedHeightSign);
    let pb_nr = p_nr.evaluate_profile_with_provenance(&p_opts).unwrap();
    assert!(pb_nr.sign_sensitive_params_unverified());
    assert_ne!(pb_nr.bridged_digest, pb_ver.bridged_digest);

    let mut p_unv1 = p_base.clone();
    p_unv1.metadata.insert("unverified.future_1d".to_string(), UntrustedText::from_utf8_lossy(b"v1"));
    let mut p_unv2 = p_base.clone();
    p_unv2.metadata.insert("unverified.future_1d".to_string(), UntrustedText::from_utf8_lossy(b"v2"));
    assert_eq!(
        p_unv1.evaluate_profile_strict(&p_opts).unwrap_err(),
        SurfaceBridgeError::UnverifiedMetadata { keys: vec!["unverified.future_1d".to_string()] }
    );
    let pb_u1 = p_unv1.evaluate_profile_with_provenance(&p_opts).unwrap();
    let pb_u2 = p_unv2.evaluate_profile_with_provenance(&p_opts).unwrap();
    assert_eq!(pb_u1.kernel_digest, pb_u2.kernel_digest);
    assert_ne!(pb_u1.bridged_digest, pb_u2.bridged_digest);

    // 6) Verify real decoded Wyko ASCII AND BCR-STM (both FileOrderUnverified with NO `unverified.row_order` key)
    //    fail strict with UnverifiedRowOrder.
    let wyko = b"Wyko ASCII Data File Format 2,0,1\nX Size,2\nY Size,2\nBlock Name,Type,Length,Value\nWavelength,7,4,1000\nRAW_DATA,3,16\n0,0,1\n0,1,2\n1,0,3\n1,1,4\n";
    let m_wyko = map(decode_pitch(wyko, "a.asc").unwrap());
    assert_eq!(m_wyko.row_order, RowOrder::FileOrderUnverified);
    assert!(!m_wyko.metadata.contains_key("unverified.row_order"));
    assert_eq!(m_wyko.evaluate_areal_strict(&opts).unwrap_err(), SurfaceBridgeError::UnverifiedRowOrder);

    let mut bcr = Vec::new();
    let bcr_hdr = "fileformat = bcrstm\r\nheadersize = 2048\r\nxpixels = 2\r\nypixels = 2\r\nxlength = 2\r\nylength = 2\r\nbit2nm = 1.0\r\nintelmode = 1\r\n";
    bcr.extend(bcr_hdr.as_bytes());
    bcr.resize(2048, b' ');
    for v in [1i16, 2, 3, 4] {
        bcr.extend(v.to_le_bytes());
    }
    let m_bcr = map(decode(&bcr, "a.bcr").unwrap());
    assert_eq!(m_bcr.row_order, RowOrder::FileOrderUnverified);
    assert!(!m_bcr.metadata.contains_key("unverified.row_order"));
    assert_eq!(m_bcr.evaluate_areal_strict(&opts).unwrap_err(), SurfaceBridgeError::UnverifiedRowOrder);
    let b_bcr = m_bcr.evaluate_areal_with_provenance(&opts).unwrap();
    assert!(!b_bcr.is_verified_input());
    assert!(b_bcr.unverified_caveats.contains_key("unverified.pitch"));

    // Keep unused import check clean: confirm decode_surface on bad bytes still fails cleanly.
    assert!(decode_surface(b"", None, &mut budget()).is_err());
    let _ = SurfaceMap::preview_stats(&m_verified).unwrap();
}
