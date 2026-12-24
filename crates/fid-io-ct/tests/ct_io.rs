#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::too_many_arguments)]

use fid_ct_voxel::{extract_isosurface_mesh, IsosurfaceOptions};
use fid_fit::contract::{Fit, FittedFeature, PointsView};
use fid_fit::ls_rnd::{default_params as rnd_default_params, SphereLs};
use fid_geo_types::FrameRef;
use fid_io_ct::{
    read_diconde, read_diconde_stack, read_metaimage, read_nrrd, read_tiff_multipage, read_tiff_slices, read_vgi,
    read_xtekct, read_zeiss_pcr, register_ct_formats, ByteOrder, CtIoError, CtIoLimits, SampleType, FORMAT_CT_DICONDE,
    FORMAT_CT_METAIMAGE, FORMAT_CT_NRRD, FORMAT_CT_TIFF_STACK, FORMAT_CT_VGI, FORMAT_CT_XTEKCT, FORMAT_CT_ZEISS_PCR,
};
use fid_io_reg::{Registry, UntrustedText};

const FRAME: FrameRef = FrameRef::from_bytes([0x55; 16]);

fn interleaved_xyz(xs: &[f64], ys: &[f64], zs: &[f64]) -> Vec<f64> {
    let mut out = Vec::with_capacity(xs.len() * 3);
    for ((&x, &y), &z) in xs.iter().zip(ys).zip(zs) {
        out.push(x);
        out.push(y);
        out.push(z);
    }
    out
}

#[test]
fn vgi_end_to_end_analytical_sphere_certifies_to_sub_nanometre_via_fid_ct_voxel_and_sphere_ls() {
    let dims = [26, 26, 26];
    let spacing_mm = [0.85, 0.85, 0.85];
    let c_mm = [0.35, -0.25, 0.15];
    let origin_mm = [
        c_mm[0] - 0.5 * ((dims[0] - 1) as f64) * spacing_mm[0],
        c_mm[1] - 0.5 * ((dims[1] - 1) as f64) * spacing_mm[1],
        c_mm[2] - 0.5 * ((dims[2] - 1) as f64) * spacing_mm[2],
    ];
    let r_mm = 7.500_000;
    let r2 = r_mm * r_mm;
    let threshold = 25_000.0;

    let mut raw = Vec::with_capacity(dims[0] * dims[1] * dims[2] * 8);
    for z in 0..dims[2] {
        let pz = origin_mm[2] + (z as f64) * spacing_mm[2];
        for y in 0..dims[1] {
            let py = origin_mm[1] + (y as f64) * spacing_mm[1];
            for x in 0..dims[0] {
                let px = origin_mm[0] + (x as f64) * spacing_mm[0];
                let d2 = (px - c_mm[0]).powi(2) + (py - c_mm[1]).powi(2) + (pz - c_mm[2]).powi(2);
                let val = threshold + 20_000.0 * ((r2 - d2) / r2);
                raw.extend_from_slice(&val.to_le_bytes());
            }
        }
    }

    let vgi = format!(
        "{{volume1}}\n[representation]\nsize = {} {} {}\n[file1]\nbitsperelement = 64\ndatatype = float\nbyteorder = little\n[geometry]\nunit = mm\nresolution = {:.6} {:.6} {:.6}\norigin = {:.6} {:.6} {:.6}\nname = ruby_sphere_phantom\n",
        dims[0], dims[1], dims[2],
        spacing_mm[0], spacing_mm[1], spacing_mm[2],
        origin_mm[0], origin_mm[1], origin_mm[2],
    );

    let doc = read_vgi(vgi.as_bytes(), &raw, FRAME, &CtIoLimits::default()).expect("read_vgi");
    assert_eq!(doc.format_id, FORMAT_CT_VGI);
    assert_eq!(doc.sample_type, SampleType::F64);
    assert_eq!(doc.byte_order, ByteOrder::Little);
    assert_eq!(doc.metadata.get(&UntrustedText::new("name")).unwrap().as_display().to_string(), "ruby_sphere_phantom");
    assert_eq!(doc.grid_digest, doc.grid.canonical_digest());

    let iso = extract_isosurface_mesh(&doc.grid, threshold, &IsosurfaceOptions::default()).expect("extract sphere");
    assert!(iso.mesh.facts().closed && iso.mesh.facts().oriented);
    let vb = iso.mesh.vertices();
    let xyz = interleaved_xyz(&vb.x, &vb.y, &vb.z);
    let view = PointsView::new(&xyz, None).expect("PointsView");
    let fit = SphereLs.fit(&view, &rnd_default_params(), None).expect("SphereLs");
    let FittedFeature::Sphere { c, r } = fit.feature else {
        panic!("expected Sphere");
    };
    assert!((r - r_mm * 0.001).abs() <= 1e-9, "VGI->CT->SphereLs radius error: {:e} m", (r - r_mm * 0.001).abs());
    let c_err =
        ((c[0] - c_mm[0] * 0.001).powi(2) + (c[1] - c_mm[1] * 0.001).powi(2) + (c[2] - c_mm[2] * 0.001).powi(2)).sqrt();
    assert!(c_err <= 1e-9, "VGI->CT->SphereLs center error: {c_err:e} m");
}

#[test]
fn xtekct_and_zeiss_pcr_decode_anisotropic_volumes_with_endian_and_skip_header() {
    let xtek = "\
[XTekCT]
Name=NikonTurbineBlade
VoxelsX=3
VoxelsY=2
VoxelsZ=2
VoxelSizeX=0.05
VoxelSizeY=0.06
VoxelSizeZ=0.07
OffsetX=1.0
OffsetY=-2.0
OffsetZ=0.5
BitsPerVoxel=32
DataType=float
XraykV=225
XrayuA=180
";
    let mut raw_f32 = Vec::new();
    for i in 0..12u32 {
        raw_f32.extend_from_slice(&(i as f32 * 10.5).to_le_bytes());
    }
    let doc_x = read_xtekct(xtek.as_bytes(), &raw_f32, FRAME, &CtIoLimits::default()).expect("read_xtekct");
    assert_eq!(doc_x.format_id, FORMAT_CT_XTEKCT);
    assert_eq!(doc_x.grid.dims(), [3, 2, 2]);
    assert!((doc_x.grid.spacing_m()[0] - 5e-5).abs() < 1e-15);
    assert!((doc_x.grid.origin_m()[1] + 0.002).abs() < 1e-15);
    assert_eq!(doc_x.grid.get(2, 1, 1), Some(11.0 * 10.5));
    assert_eq!(doc_x.metadata.get(&UntrustedText::new("xraykv")).unwrap().as_display().to_string(), "225");

    let pcr = "\
[VolumeData]
Volume_SizeX=2
Volume_SizeY=2
Volume_SizeZ=2
Voxel_Size=25.0
Unit=um
Format=uint16
ByteOrder=big
HeaderSize=8
Scanner=ZEISS METROTOM 1500
";
    let mut raw_vol = vec![0xAAu8; 8];
    for v in [100u16, 200, 300, 400, 500, 600, 700, 800] {
        raw_vol.extend_from_slice(&v.to_be_bytes());
    }
    let doc_z = read_zeiss_pcr(pcr.as_bytes(), &raw_vol, FRAME, &CtIoLimits::default()).expect("read_zeiss_pcr");
    assert_eq!(doc_z.format_id, FORMAT_CT_ZEISS_PCR);
    assert_eq!(doc_z.sample_type, SampleType::U16);
    assert_eq!(doc_z.byte_order, ByteOrder::Big);
    assert!((doc_z.grid.spacing_m()[0] - 25.0e-6).abs() < 1e-18);
    assert_eq!(doc_z.grid.get(1, 1, 1), Some(800.0));
}

#[test]
fn nrrd_inline_raw_and_detached_ascii_plus_metaimage_mha_and_mhd_roundtrip() {
    let nrrd_hdr = "\
NRRD0004
type: uint16
dimension: 3
sizes: 2 2 2
space directions: (0.2,0,0) (0,0.3,0) (0,0,0.4)
space origin: (1.0,2.0,3.0)
space units: \"mm\" \"mm\" \"mm\"
endian: little
encoding: raw
scanner\x1b:=MicroCT-3D

";
    let mut nrrd_bytes = nrrd_hdr.as_bytes().to_vec();
    for v in 1u16..=8 {
        nrrd_bytes.extend_from_slice(&(v * 1000).to_le_bytes());
    }
    let doc_n1 = read_nrrd(&nrrd_bytes, None, FRAME, &CtIoLimits::default()).expect("read_nrrd inline");
    assert_eq!(doc_n1.format_id, FORMAT_CT_NRRD);
    assert!((doc_n1.grid.spacing_m()[2] - 0.0004).abs() < 1e-15);
    assert_eq!(doc_n1.grid.get(1, 1, 1), Some(8000.0));
    // Verify C6 UntrustedText escapes ESC control byte in custom NRRD key!
    let key_escaped = doc_n1.metadata.keys().next().unwrap().as_display().to_string();
    assert_eq!(key_escaped, "scanner\\u{1b}");
    assert_eq!(doc_n1.metadata.get(&UntrustedText::new("scanner\x1b")).unwrap().as_display().to_string(), "MicroCT-3D");

    let nhdr = "\
NRRD0004
type: uint16
dimension: 3
sizes: 2 2 2
space directions: (0.2,0,0) (0,0.3,0) (0,0,0.4)
space origin: (1.0,2.0,3.0)
space units: \"mm\" \"mm\" \"mm\"
encoding: ascii
data file: volume.txt
";
    let ascii = b"1000 2000 3000 4000\n5000 6000 7000 8000\n";
    let doc_n2 = read_nrrd(nhdr.as_bytes(), Some(ascii), FRAME, &CtIoLimits::default()).expect("read_nrrd ascii");
    assert_eq!(doc_n1.grid_digest, doc_n2.grid_digest);

    let mha_hdr = "\
ObjectType = Image
NDims = 3
BinaryData = True
ElementByteOrderMSB = True
CompressedData = False
TransformMatrix = 1 0 0 0 1 0 0 0 1
DimSize = 2 2 2
ElementSpacing = 0.2 0.3 0.4
Offset = 1.0 2.0 3.0
ElementType = MET_FLOAT
ElementDataFile = LOCAL
";
    let mut mha_bytes = mha_hdr.as_bytes().to_vec();
    for v in 1..=8 {
        mha_bytes.extend_from_slice(&((v as f32) * 1000.0).to_be_bytes());
    }
    let doc_m = read_metaimage(&mha_bytes, None, FRAME, &CtIoLimits::default()).expect("read_metaimage .mha");
    assert_eq!(doc_m.format_id, FORMAT_CT_METAIMAGE);
    assert_eq!(doc_m.grid_digest, doc_n1.grid_digest);

    let mhd = mha_hdr.replace("LOCAL", "part.raw");
    let raw_be: Vec<u8> = (1..=8).flat_map(|v| ((v as f32) * 1000.0).to_be_bytes()).collect();
    let doc_mhd = read_metaimage(mhd.as_bytes(), Some(&raw_be), FRAME, &CtIoLimits::default()).expect("read .mhd");
    assert_eq!(doc_mhd.grid_digest, doc_n1.grid_digest);
}

fn push_explicit_tag(buf: &mut Vec<u8>, group: u16, elem: u16, vr: &[u8; 2], val: &[u8], be: bool) {
    let put_u16 = |b: &mut Vec<u8>, x: u16| {
        if be {
            b.extend_from_slice(&x.to_be_bytes());
        } else {
            b.extend_from_slice(&x.to_le_bytes());
        }
    };
    let put_u32 = |b: &mut Vec<u8>, x: u32| {
        if be {
            b.extend_from_slice(&x.to_be_bytes());
        } else {
            b.extend_from_slice(&x.to_le_bytes());
        }
    };
    put_u16(buf, group);
    put_u16(buf, elem);
    buf.extend_from_slice(vr);
    let pad = if val.len() % 2 == 1 { 1 } else { 0 };
    let total = val.len() + pad;
    if matches!(vr, b"OB" | b"OW" | b"UN" | b"UT") {
        put_u16(buf, 0);
        put_u32(buf, total as u32);
    } else {
        put_u16(buf, total as u16);
    }
    buf.extend_from_slice(val);
    if pad == 1 {
        buf.push(if vr == b"UI" { 0 } else { b' ' });
    }
}

fn push_implicit_le_tag(buf: &mut Vec<u8>, group: u16, elem: u16, val: &[u8]) {
    buf.extend_from_slice(&group.to_le_bytes());
    buf.extend_from_slice(&elem.to_le_bytes());
    let pad = if val.len() % 2 == 1 { 1 } else { 0 };
    buf.extend_from_slice(&((val.len() + pad) as u32).to_le_bytes());
    buf.extend_from_slice(val);
    if pad == 1 {
        buf.push(b' ');
    }
}

fn build_diconde_explicit(
    nx: u16,
    ny: u16,
    frames: Option<usize>,
    z_mm: f64,
    slope: &str,
    intercept: &str,
    pixels: &[u16],
    big_endian: bool,
) -> Vec<u8> {
    let mut b = vec![0u8; 128];
    b.extend_from_slice(b"DICM");
    let ts = if big_endian { b"1.2.840.10008.1.2.2".as_slice() } else { b"1.2.840.10008.1.2.1".as_slice() };
    // Group 0002 is ALWAYS Explicit VR LE.
    push_explicit_tag(&mut b, 0x0002, 0x0010, b"UI", ts, false);
    push_explicit_tag(&mut b, 0x0008, 0x0070, b"LO", b"MetrologyMavenCT", big_endian);
    push_explicit_tag(&mut b, 0x0010, 0x0010, b"PN", b"TURBINE_BLADE_01", big_endian);
    push_explicit_tag(&mut b, 0x0018, 0x0050, b"DS", b"0.5", big_endian);
    push_explicit_tag(&mut b, 0x0020, 0x0032, b"DS", format!("0.0\\0.0\\{z_mm:.3}").as_bytes(), big_endian);
    let u16_b = |x: u16| if big_endian { x.to_be_bytes() } else { x.to_le_bytes() };
    push_explicit_tag(&mut b, 0x0028, 0x0002, b"US", &u16_b(1), big_endian);
    if let Some(nf) = frames {
        push_explicit_tag(&mut b, 0x0028, 0x0008, b"IS", nf.to_string().as_bytes(), big_endian);
    }
    push_explicit_tag(&mut b, 0x0028, 0x0010, b"US", &u16_b(ny), big_endian);
    push_explicit_tag(&mut b, 0x0028, 0x0011, b"US", &u16_b(nx), big_endian);
    push_explicit_tag(&mut b, 0x0028, 0x0030, b"DS", b"0.25\\0.20", big_endian);
    push_explicit_tag(&mut b, 0x0028, 0x0100, b"US", &u16_b(16), big_endian);
    push_explicit_tag(&mut b, 0x0028, 0x0103, b"US", &u16_b(0), big_endian);
    push_explicit_tag(&mut b, 0x0028, 0x1052, b"DS", intercept.as_bytes(), big_endian);
    push_explicit_tag(&mut b, 0x0028, 0x1053, b"DS", slope.as_bytes(), big_endian);
    // In Big-Endian, include a private tag in group 0x0200 (bytes `02 00`!) to verify monotonic exit from group 0002!
    if big_endian {
        push_explicit_tag(&mut b, 0x0200, 0x0001, b"LO", b"BE_GROUP_0200_CHECK", true);
    }
    let mut pix_bytes = Vec::with_capacity(pixels.len() * 2);
    for &p in pixels {
        pix_bytes.extend_from_slice(&u16_b(p));
    }
    push_explicit_tag(&mut b, 0x7FE0, 0x0010, b"OW", &pix_bytes, big_endian);
    b
}

#[test]
fn diconde_explicit_le_be_implicit_le_and_slice_stack_uniformity() {
    let pix: Vec<u16> = vec![100, 200, 300, 400, 500, 600, 700, 800];
    let dcm_le = build_diconde_explicit(2, 2, Some(2), 1.0, "2.0", "-100.0", &pix, false);
    let doc_le = read_diconde(&dcm_le, FRAME, &CtIoLimits::default()).expect("read_diconde LE");
    assert_eq!(doc_le.format_id, FORMAT_CT_DICONDE);
    assert_eq!(doc_le.grid.dims(), [2, 2, 2]);
    assert!((doc_le.grid.spacing_m()[0] - 0.00020).abs() < 1e-15);
    assert!((doc_le.grid.spacing_m()[1] - 0.00025).abs() < 1e-15);
    assert!((doc_le.grid.spacing_m()[2] - 0.00050).abs() < 1e-15);
    assert_eq!(doc_le.grid.get(0, 0, 0), Some(100.0));
    assert_eq!(doc_le.grid.get(1, 1, 1), Some(1500.0));
    assert_eq!(
        doc_le.metadata.get(&UntrustedText::new("component_name")).unwrap().as_display().to_string(),
        "TURBINE_BLADE_01"
    );

    // Explicit VR Big-Endian (including group 0x0200 tag!) produces identical grid_digest!
    let dcm_be = build_diconde_explicit(2, 2, Some(2), 1.0, "2.0", "-100.0", &pix, true);
    let doc_be = read_diconde(&dcm_be, FRAME, &CtIoLimits::default()).expect("read_diconde BE");
    assert_eq!(doc_be.byte_order, ByteOrder::Big);
    assert_eq!(doc_be.grid_digest, doc_le.grid_digest);

    // Implicit VR Little-Endian (1.2.840.10008.1.2) produces identical grid_digest!
    let mut dcm_imp = vec![0u8; 128];
    dcm_imp.extend_from_slice(b"DICM");
    push_explicit_tag(&mut dcm_imp, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2", false);
    push_implicit_le_tag(&mut dcm_imp, 0x0018, 0x0050, b"0.5");
    push_implicit_le_tag(&mut dcm_imp, 0x0020, 0x0032, b"0.0\\0.0\\1.000");
    push_implicit_le_tag(&mut dcm_imp, 0x0028, 0x0008, b"2");
    push_implicit_le_tag(&mut dcm_imp, 0x0028, 0x0010, &2u16.to_le_bytes());
    push_implicit_le_tag(&mut dcm_imp, 0x0028, 0x0011, &2u16.to_le_bytes());
    push_implicit_le_tag(&mut dcm_imp, 0x0028, 0x0030, b"0.25\\0.20");
    push_implicit_le_tag(&mut dcm_imp, 0x0028, 0x0100, &16u16.to_le_bytes());
    push_implicit_le_tag(&mut dcm_imp, 0x0028, 0x1052, b"-100.0");
    push_implicit_le_tag(&mut dcm_imp, 0x0028, 0x1053, b"2.0");
    let raw_pix: Vec<u8> = pix.iter().flat_map(|p| p.to_le_bytes()).collect();
    push_implicit_le_tag(&mut dcm_imp, 0x7FE0, 0x0010, &raw_pix);
    let doc_imp = read_diconde(&dcm_imp, FRAME, &CtIoLimits::default()).expect("read_diconde Implicit LE");
    assert_eq!(doc_imp.grid_digest, doc_le.grid_digest);

    // Unsorted uniform 2D slice stack sorts cleanly by Z
    let s_hi = build_diconde_explicit(2, 2, None, 1.5, "2.0", "-100.0", &pix[4..8], false);
    let s_lo = build_diconde_explicit(2, 2, None, 1.0, "2.0", "-100.0", &pix[0..4], false);
    let stack_doc = read_diconde_stack(&[&s_hi, &s_lo], None, FRAME, &CtIoLimits::default()).expect("diconde stack");
    assert_eq!(stack_doc.grid_digest, doc_le.grid_digest);

    // Non-uniform Z stack (1.0, 1.5, 3.0) fails closed!
    let s_far = build_diconde_explicit(2, 2, None, 3.0, "2.0", "-100.0", &pix[0..4], false);
    assert_eq!(
        read_diconde_stack(&[&s_lo, &s_hi, &s_far], None, FRAME, &CtIoLimits::default()).unwrap_err().code(),
        "ct_io.invalid_field"
    );

    // Oversized PixelSpacing bomb ("1\\1\\1\\1...") fails immediately with zero amplification!
    let mut bad_ps = vec![0u8; 128];
    bad_ps.extend_from_slice(b"DICM");
    push_explicit_tag(&mut bad_ps, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2.1", false);
    push_explicit_tag(&mut bad_ps, 0x0028, 0x0030, b"DS", b"0.2\\0.2\\0.2\\0.2", false);
    assert_eq!(read_diconde(&bad_ps, FRAME, &CtIoLimits::default()).unwrap_err().code(), "ct_io.invalid_field");
}

fn build_tiff_u16_or_f32(
    pages_bytes: &[Vec<u8>],
    w: u16,
    h: u16,
    bits: u16,
    sample_format: u16,
    compression_u32: u32,
    compression_long_type: bool,
    big_endian: bool,
) -> Vec<u8> {
    let put_u16 = |b: &mut Vec<u8>, x: u16| {
        if big_endian {
            b.extend_from_slice(&x.to_be_bytes());
        } else {
            b.extend_from_slice(&x.to_le_bytes());
        }
    };
    let put_u32 = |b: &mut Vec<u8>, x: u32| {
        if big_endian {
            b.extend_from_slice(&x.to_be_bytes());
        } else {
            b.extend_from_slice(&x.to_le_bytes());
        }
    };
    let mut buf = Vec::new();
    buf.extend_from_slice(if big_endian { b"MM\x00\x2A" } else { b"II\x2A\x00" });
    put_u32(&mut buf, 8);

    for (p_idx, strip_data) in pages_bytes.iter().enumerate() {
        let ifd_start = buf.len();
        let num_entries: u16 = 11;
        let entries_size = 2 + usize::from(num_entries) * 12 + 4;
        let xres_off = (ifd_start + entries_size) as u32;
        let yres_off = xres_off + 8;
        let strip_off = yres_off + 8;
        let next_ifd = if p_idx + 1 < pages_bytes.len() { strip_off + (strip_data.len() as u32) } else { 0u32 };

        put_u16(&mut buf, num_entries);
        let push_short = |b: &mut Vec<u8>, tag: u16, val: u16| {
            put_u16(b, tag);
            put_u16(b, 3);
            put_u32(b, 1);
            put_u16(b, val);
            put_u16(b, 0);
        };
        let push_long = |b: &mut Vec<u8>, tag: u16, val: u32| {
            put_u16(b, tag);
            put_u16(b, 4);
            put_u32(b, 1);
            put_u32(b, val);
        };
        push_long(&mut buf, 256, u32::from(w));
        push_long(&mut buf, 257, u32::from(h));
        push_short(&mut buf, 258, bits);
        if compression_long_type {
            push_long(&mut buf, 259, compression_u32);
        } else {
            push_short(&mut buf, 259, compression_u32 as u16);
        }
        push_long(&mut buf, 273, strip_off);
        push_short(&mut buf, 277, 1);
        push_long(&mut buf, 279, strip_data.len() as u32);
        put_u16(&mut buf, 282);
        put_u16(&mut buf, 5);
        put_u32(&mut buf, 1);
        put_u32(&mut buf, xres_off);
        put_u16(&mut buf, 283);
        put_u16(&mut buf, 5);
        put_u32(&mut buf, 1);
        put_u32(&mut buf, yres_off);
        push_short(&mut buf, 296, 3); // cm
        push_short(&mut buf, 339, sample_format);
        put_u32(&mut buf, next_ifd);

        put_u32(&mut buf, 100);
        put_u32(&mut buf, 1);
        put_u32(&mut buf, 100);
        put_u32(&mut buf, 1);
        buf.extend_from_slice(strip_data);
    }
    buf
}

#[test]
fn tiff_stacks_decode_u16_packbits_be_f32_and_enforce_cumulative_max_voxels_and_u16_tags() {
    let s0 = [1000u16, 2000, 3000, 4000];
    let s1 = [5000u16, 6000, 7000, 8000];
    let raw0: Vec<u8> = s0.iter().flat_map(|v| v.to_le_bytes()).collect();
    let raw1: Vec<u8> = s1.iter().flat_map(|v| v.to_le_bytes()).collect();
    let pb0: Vec<u8> = std::iter::once((raw0.len() - 1) as u8).chain(raw0.iter().copied()).collect();
    let pb1: Vec<u8> = std::iter::once((raw1.len() - 1) as u8).chain(raw1.iter().copied()).collect();

    let mp_raw = build_tiff_u16_or_f32(&[raw0.clone(), raw1.clone()], 2, 2, 16, 1, 1, false, false);
    let mp_pb = build_tiff_u16_or_f32(&[pb0.clone(), pb1.clone()], 2, 2, 16, 1, 32773, false, false);

    let doc_raw =
        read_tiff_multipage(&mp_raw, 0.0002, None, [0.0; 3], FRAME, &CtIoLimits::default()).expect("tiff raw");
    let doc_pb = read_tiff_multipage(&mp_pb, 0.0002, None, [0.0; 3], FRAME, &CtIoLimits::default()).expect("tiff pb");
    assert_eq!(doc_raw.format_id, FORMAT_CT_TIFF_STACK);
    assert_eq!(doc_raw.grid_digest, doc_pb.grid_digest);
    assert!((doc_raw.grid.spacing_m()[0] - 0.0001).abs() < 1e-15);

    // Big-Endian 32-bit IEEE float (SampleFormat = 3) produces bit-identical VoxelGrid!
    let f0_be: Vec<u8> = s0.iter().flat_map(|&v| (f32::from(v)).to_be_bytes()).collect();
    let f1_be: Vec<u8> = s1.iter().flat_map(|&v| (f32::from(v)).to_be_bytes()).collect();
    let mp_f32_be = build_tiff_u16_or_f32(&[f0_be, f1_be], 2, 2, 32, 3, 1, false, true);
    let doc_f32_be =
        read_tiff_multipage(&mp_f32_be, 0.0002, None, [0.0; 3], FRAME, &CtIoLimits::default()).expect("tiff f32 BE");
    assert_eq!(doc_f32_be.byte_order, ByteOrder::Big);
    assert_eq!(doc_f32_be.sample_type, SampleType::F32);
    assert_eq!(doc_f32_be.grid_digest, doc_raw.grid_digest);

    // Cumulative max_voxels enforcement across read_tiff_slices (each slice = 4 voxels, limit = 6 -> fails on slice 2!)
    let t0 = build_tiff_u16_or_f32(&[pb0], 2, 2, 16, 1, 32773, false, false);
    let t1 = build_tiff_u16_or_f32(&[pb1], 2, 2, 16, 1, 32773, false, false);
    let tight = CtIoLimits { max_voxels: 6, ..CtIoLimits::default() };
    assert_eq!(
        read_tiff_slices(&[&t0, &t1], 0.0002, None, [0.0; 3], FRAME, &tight).unwrap_err().code(),
        "ct_io.budget_exceeded"
    );

    // LONG Compression = 65537 (0x0001_0001) MUST NOT silently truncate to 1!
    let bad_comp = build_tiff_u16_or_f32(&[raw0, raw1], 2, 2, 16, 1, 0x0001_0001, true, false);
    assert_eq!(
        read_tiff_multipage(&bad_comp, 0.0002, None, [0.0; 3], FRAME, &CtIoLimits::default()).unwrap_err().code(),
        "ct_io.invalid_field"
    );
}

#[test]
fn registry_detects_all_seven_ct_formats_and_hostile_inputs_fail_closed() {
    let mut reg = Registry::new();
    let descs = register_ct_formats(&mut reg).expect("register_ct_formats");
    assert_eq!(descs.len(), 7);

    assert_eq!(reg.detect(b"NRRD0004\ntype: uint16\n", 22, None, None).unwrap().as_str(), FORMAT_CT_NRRD);
    let mut dcm_prefix = vec![0u8; 140];
    dcm_prefix[128..132].copy_from_slice(b"DICM");
    assert_eq!(reg.detect(&dcm_prefix, 140, None, None).unwrap().as_str(), FORMAT_CT_DICONDE);
    assert_eq!(reg.detect(b"ObjectType = Image\nNDims = 3\n", 29, None, None).unwrap().as_str(), FORMAT_CT_METAIMAGE);
    assert_eq!(reg.detect(b"[XTekCT]\nVoxelsX=10\n", 20, None, None).unwrap().as_str(), FORMAT_CT_XTEKCT);
    assert_eq!(reg.detect(b"{volume1}\nsize = 2 2 2\n", 23, None, None).unwrap().as_str(), FORMAT_CT_VGI);
    assert_eq!(reg.detect(b"Volume_SizeX=10\n", 16, None, None).unwrap().as_str(), FORMAT_CT_ZEISS_PCR);
    assert_eq!(reg.detect(b"II\x2A\x00\x08\x00\x00\x00", 8, None, None).unwrap().as_str(), FORMAT_CT_TIFF_STACK);

    // Hostile cases: compressed NRRD, garbage magic NRRD, sheared NRRD, rotated MetaImage, compressed MetaImage,
    // compressed DICONDE, NaN voxel, cyclic TIFF IFD, budget bomb
    let gz_nrrd = b"NRRD0004\ntype: uint8\ndimension: 3\nsizes: 2 2 2\nspacings: 1 1 1\nencoding: gzip\n\n\x1f\x8b";
    assert_eq!(
        read_nrrd(gz_nrrd, None, FRAME, &CtIoLimits::default()).unwrap_err().code(),
        "ct_io.unsupported_encoding"
    );
    let bad_magic_nrrd =
        b"NRRD0004garbage\ntype: uint8\ndimension: 3\nsizes: 2 2 2\nspacings: 1 1 1\nencoding: raw\n\n12345678";
    assert_eq!(
        read_nrrd(bad_magic_nrrd, None, FRAME, &CtIoLimits::default()).unwrap_err().code(),
        "ct_io.format_unknown"
    );

    let sheared_nrrd = b"NRRD0004\ntype: uint8\ndimension: 3\nsizes: 2 2 2\nspace directions: (1,0.5,0) (0,1,0) (0,0,1)\nencoding: raw\n\n12345678";
    assert_eq!(read_nrrd(sheared_nrrd, None, FRAME, &CtIoLimits::default()).unwrap_err().code(), "ct_io.invalid_field");

    let rot_mha = b"ObjectType = Image\nNDims = 3\nTransformMatrix = 0 1 0 -1 0 0 0 0 1\nDimSize = 2 2 2\nElementSpacing = 1 1 1\nElementType = MET_UCHAR\nElementDataFile = LOCAL\n12345678";
    assert_eq!(read_metaimage(rot_mha, None, FRAME, &CtIoLimits::default()).unwrap_err().code(), "ct_io.invalid_field");

    let z_mha = b"ObjectType = Image\nNDims = 3\nCompressedData = True\nDimSize = 2 2 2\nElementSpacing = 1 1 1\nElementType = MET_UCHAR\nElementDataFile = LOCAL\n12345678";
    assert_eq!(
        read_metaimage(z_mha, None, FRAME, &CtIoLimits::default()).unwrap_err().code(),
        "ct_io.unsupported_encoding"
    );

    let mut comp_dcm = vec![0u8; 128];
    comp_dcm.extend_from_slice(b"DICM");
    push_explicit_tag(&mut comp_dcm, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2.4.70", false);
    assert_eq!(
        read_diconde(&comp_dcm, FRAME, &CtIoLimits::default()).unwrap_err().code(),
        "ct_io.unsupported_encoding"
    );

    let vgi_f32 = b"{volume1}\nsize = 2 2 2\nresolution = 1 1 1\nbitsperelement = 32\ndatatype = float\n";
    let mut nan_raw = Vec::new();
    for i in 0..8 {
        let v = if i == 3 { f32::NAN } else { 1.0 };
        nan_raw.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(
        read_vgi(vgi_f32, &nan_raw, FRAME, &CtIoLimits::default()).unwrap_err(),
        CtIoError::NonFiniteVoxel { index: 3 }
    );

    let mut cyclic = build_tiff_u16_or_f32(&[vec![0u8; 8]], 2, 2, 16, 1, 1, false, false);
    let next_ifd_pos = 8 + 2 + 11 * 12;
    cyclic[next_ifd_pos..next_ifd_pos + 4].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(
        read_tiff_multipage(&cyclic, 0.001, None, [0.0; 3], FRAME, &CtIoLimits::default()).unwrap_err().code(),
        "ct_io.invalid_field"
    );

    let bomb_vgi =
        b"{volume1}\nsize = 10000 10000 10000\nresolution = 1 1 1\nbitsperelement = 16\ndatatype = unsigned integer\n";
    assert_eq!(read_vgi(bomb_vgi, &[], FRAME, &CtIoLimits::default()).unwrap_err().code(), "ct_io.budget_exceeded");
}
