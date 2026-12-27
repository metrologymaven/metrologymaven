use crate::{decode, failure, MM};
use fid_io_vendor_dim::{detect_dim_format, is_ambiguous_extension, DimError, DimFormat};

const CIRCLE: &str = "BORE, 1, 2, 3, 0, 0, 1, 9\nBORE HITS, 1, 2, 3, 1, 0, 0\n";

fn found(bytes: &[u8], name: Option<&str>) -> Option<(DimFormat, bool)> {
    detect_dim_format(bytes, name).map(|d| (d.format, d.by_magic))
}

#[test]
fn documented_signatures_win_over_the_name() {
    for (text, format) in [
        ("0\nSECTION\n2\nHEADER\n", DimFormat::AutoCadDxf),
        ("999\r\nwritten by hand\r\n  0\r\nSECTION\r\n", DimFormat::AutoCadDxf),
        ("AutoCAD Binary DXF\r\n\u{1a}\0", DimFormat::AutoCadDxf),
        ("$$ comment\n\nfilnam/'part',04.0\n", DimFormat::DmisOutput),
        ("PART = HEADER / 20\n", DimFormat::VdaFs),
        ("POS7 AX:X, 1.0, 0.1, 0.1, 1.0, 0.0, 0.0\n", DimFormat::PcDmisGeneric),
        (CIRCLE, DimFormat::PcDmisGeneric),
    ] {
        assert_eq!(found(text.as_bytes(), None), Some((format, true)), "{text:?}");
        assert_eq!(found(text.as_bytes(), Some("wrong.pts")), Some((format, true)), "{text:?}");
    }
}

#[test]
fn a_long_file_with_a_character_across_the_window_is_still_recognised() {
    let mut text = b"0\nSECTION\n2\nHEADER\n999\n".to_vec();
    while text.len() < 4095 {
        text.push(b'x');
    }
    text.extend_from_slice("\u{e4}\n".as_bytes());
    assert_eq!(found(&text, None), Some((DimFormat::AutoCadDxf, true)));
}

#[test]
fn invented_signatures_are_gone() {
    for text in
        ["#PIF 2.0\n", "LSF\0binary", "id\tactual\n", "chr\tactual\n", "planid\tpartnb\tid\n", "C1, 1, 2, 3\n", ""]
    {
        assert_eq!(found(text.as_bytes(), None), None, "{text:?}");
    }
}

#[test]
fn stubs_are_recognised_and_say_why_they_are_not_read() {
    for (name, format) in [
        ("a.pif", DimFormat::PolyWorksPif),
        ("a.stats", DimFormat::PcDmisStats),
        ("a.SA", DimFormat::SpatialAnalyzer),
        ("a.g3d", DimFormat::ZeissGomAtos),
        ("a.geo", DimFormat::MitutoyoGeo),
        ("a.mea", DimFormat::MitutoyoGeo),
        ("a.nfl", DimFormat::CamioNfl),
        ("a.npts", DimFormat::CamioNfl),
        ("a.x4", DimFormat::MetrologX4),
        ("a.rtn", DimFormat::OgpRtn),
    ] {
        let error = decode(b"1 2 3\n", name, MM).unwrap_err();
        assert_eq!(error, DimError::UnimplementedFormat(format), "{name}");
        let reason = format.stub_reason().unwrap();
        assert!(error.to_string().ends_with(reason), "{name}");
    }
}

#[test]
fn faro_goes_to_a_plugin() {
    let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0];
    assert_eq!(found(&ole2, Some("scan.fls")), Some((DimFormat::FaroFlsBinary, true)));
    assert_eq!(found(b"other", Some("scan.fls")), Some((DimFormat::FaroFlsBinary, false)));
    // Every old Office file starts like this.
    assert_eq!(found(&ole2, None), None);
    assert_eq!(decode(&ole2, "scan.fls", MM).unwrap_err(), DimError::PluginRequired(DimFormat::FaroFlsBinary));
}

#[test]
fn asc_is_ambiguous_and_other_names_are_unknown() {
    assert_eq!(failure("1 2 3\n", "scan.asc", MM), "format_ambiguous");
    assert_eq!(failure("1 2 3\n", "scan.unknown", MM), "format_unknown");
    assert_eq!(found(b"1 2 3\n", None), None);
    assert_eq!(found(b"1 2 3\n", Some("scan.xyz")), Some((DimFormat::AsciiXyz, false)));
    assert!(decode(b"1 2 3\n", "scan.xyz", MM).is_ok());
    for surface in [
        "Zygo XYZ Data File\n1 2 3\n",
        "\u{feff}Zygo XYZ Data File\n1 2 3\n",
        "  Zygo XYZ Data File - Format 1\n1 2 3\n",
        "\nZygo XYZ Data File - Format 1\n1 2 3\n",
        "\u{feff}  Zygo XYZ Data File - Format 1\n1 2 3\n",
        "\tZygo ASCII Data File - Format 1\n1 2 3\n",
        "Zygo ASCII Data File\n1 2 3\n",
        "Wyko ASCII Data File\n1 2 3\n",
        " Wyko ASCII Data File\n1 2 3\n",
    ] {
        assert_eq!(found(surface.as_bytes(), Some("scan.xyz")), None, "{surface:?}");
        assert_eq!(failure(surface, "scan.xyz", MM), "format_unknown", "{surface:?}");
        assert_eq!(failure(surface, "scan.xyz", None), "format_unknown", "{surface:?}");
    }
}

#[test]
fn dotfiles_path_prefixes_and_text_signatures_preceding_fls_align_with_registry() {
    // Dotfiles and extensions inside parent directory components are rejected.
    for (bytes, name) in [
        (b"1 2 3\n".as_slice(), ".xyz"),
        (b"1 2 3\n".as_slice(), "/.xyz"),
        (b"opaque".as_slice(), ".fls"),
        (b"opaque".as_slice(), "/.fls"),
        (b"opaque".as_slice(), "dir.fls/readme"),
        (b"opaque".as_slice(), "dir.fls\\readme"),
    ] {
        assert_eq!(found(bytes, Some(name)), None, "{name}");
    }
    assert!(!is_ambiguous_extension(".asc"));
    assert!(!is_ambiguous_extension("dir.asc/readme"));
    assert!(is_ambiguous_extension("dir/scan.ASC"));

    // Valid text signatures win even if the file was misnamed `.fls`.
    for (bytes, expected) in [
        (b"0\nSECTION\n2\nENTITIES\n".as_slice(), DimFormat::AutoCadDxf),
        (b"FILNAM/'P'\nENDFIL\n".as_slice(), DimFormat::DmisOutput),
        (b"PART = HEADER / 20\n".as_slice(), DimFormat::VdaFs),
        (b"POS7 AX:X, 1, 0.1, 0.1, 1, 0, 0\n".as_slice(), DimFormat::PcDmisGeneric),
    ] {
        assert_eq!(found(bytes, Some("misnamed.fls")), Some((expected, true)));
    }
}
