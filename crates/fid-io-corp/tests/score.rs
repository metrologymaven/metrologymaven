//! The binary/ASCII source cubes were made outside the readers under test.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use fid_canon::{
    to_canonical_bytes,
    CValue::{self, Arr, Bool, Num, Obj, Str},
};
use fid_io_corp::score::*;
use fid_io_reg::{Budget, LimitRequest, Principal, RootAccess, RootId, RootSet};
use std::{collections::BTreeMap, fs, path::Path};
fn roots() -> RootSet {
    let mut r = RootSet::new();
    r.insert(
        RootId::new("in").unwrap(),
        RootAccess::Import,
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/corp/score"),
    );
    r
}
fn p(key: &str, name: &str) -> CValue {
    Obj(BTreeMap::from([(key.into(), Str(format!("root:in/{name}")))]))
}
fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    let Obj(o) = v else { panic!("not object {v:?}") };
    o
}
fn files(v: &CValue) -> &[CValue] {
    let Arr(a) = &obj(v)["files"] else { panic!() };
    a
}
#[test]
fn cubes_and_hostile_entry_are_reproducible() {
    let score = || run(&roots(), Principal::Script, &p("manifest", "stl.toml")).unwrap();
    let result = score();
    assert_eq!(to_canonical_bytes(&result).unwrap(), to_canonical_bytes(&score()).unwrap());
    assert_eq!(obj(&result)["roundtrip_score"], Str("1.0".into()), "{result:?}");
    assert_eq!(obj(&result)["accepted"], Str("2".into()));
    let files = files(&result);
    assert_eq!(files.len(), 3);
    for item in &files[..2] {
        let row = obj(item);
        assert_eq!(row["counts_match"], Bool(true));
        assert_eq!(row["roundtrip_equal"], Bool(true));
        assert_eq!(row["max_coord_diff_m"], Num(0.));
        assert_eq!(obj(&obj(&row["entities"])["facets"])["kept"], Str("12".into()));
        assert_eq!(obj(&obj(&row["entities"])["facets"])["lost"], Str("0".into()));
    }
    assert_eq!(obj(&files[2])["expected_error_match"], Bool(true), "{result:?}");
}
struct Lossy(fn(&mut [u8]) -> Result<()>);
impl FormatNormaliser for Lossy {
    type Document = <Formats as FormatNormaliser>::Document;
    fn format(&self, id: &str) -> Result<&'static str> {
        Formats.format(id)
    }
    fn has_writer(&self, id: &str) -> bool {
        Formats.has_writer(id)
    }
    fn read(&self, id: &str, bytes: &[u8], b: &mut Budget) -> Result<Self::Document> {
        Formats.read(id, bytes, b)
    }
    fn normalise(&self, d: &Self::Document, b: &mut Budget) -> Result<NormalisedDoc> {
        Formats.normalise(d, b)
    }
    fn write(&self, d: &Self::Document, max: u64) -> Result<Vec<u8>> {
        let mut bytes = Formats.write(d, max)?;
        (self.0)(&mut bytes)?;
        Ok(bytes)
    }
}
#[test]
fn one_changed_bit_is_visible() {
    let writer = Lossy(|bytes| {
        // First float of vertex 3 of facet 1, one ULP at x = 1 m.
        *bytes.get_mut(84 + 12 + 2 * 12).ok_or("truncated_file")? ^= 1;
        Ok(())
    });
    let value = run_with(&writer, &roots(), Principal::Script, &p("manifest", "stl.toml")).unwrap();
    assert_eq!(obj(&value)["roundtrip_score"], Str("0.0".into()));
    for item in &files(&value)[..2] {
        assert_eq!(obj(item)["roundtrip_equal"], Bool(false));
        assert_eq!(obj(item)["max_coord_diff_m"], Num(f64::from(f32::EPSILON)));
    }
}
#[test]
fn ptx_checks_counts_and_omits_score() {
    let value = run(&roots(), Principal::Script, &p("manifest", "ptx.toml")).unwrap();
    assert!(!obj(&value).contains_key("roundtrip_score"));
    assert_eq!(obj(&value)["roundtrip"], Str("not_applicable".into()));
    assert_eq!(obj(&files(&value)[0])["counts_match"], Bool(true), "{value:?}");
}
#[test]
fn single_and_manifest_boundaries() {
    let one = run(&roots(), Principal::Agent, &p("source", "cube_binary.stl")).unwrap();
    assert_eq!(obj(&one)["equal"], Str("1".into()));
    let manifest = p("manifest", "stl.toml");
    let denied = run_checked(&Formats, &roots(), Principal::Agent, &manifest, |k, h| {
        if k == "source" && h.ends_with("short.stl") {
            Err("access_denied")
        } else {
            Ok(())
        }
    });
    assert_eq!(denied, Err("access_denied"));
    let temp = std::env::temp_dir().join(format!("stl-score-{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    let mut root = RootSet::new();
    root.insert(RootId::new("in").unwrap(), RootAccess::Import, &temp);
    let text = include_str!("../../../fixtures/io/corp/score/stl.toml");
    fs::write(temp.join("stl.toml"), text).unwrap();
    fs::write(temp.join("cube_binary.stl"), b"changed").unwrap();
    assert_eq!(run(&root, Principal::Agent, &manifest), Err("digest_mismatch"));
    let network = text.replace("path = \"cube_binary.stl\"", "url = \"https://example.invalid/cube.stl\"");
    fs::write(temp.join("stl.toml"), network).unwrap();
    assert_eq!(run(&root, Principal::Agent, &manifest), Err("network_refused"));
    fs::remove_dir_all(&temp).unwrap();
}

#[test]
fn document_and_transcription_use_native_roundtrips() {
    let mut root = RootSet::new();
    root.insert(
        RootId::new("in").unwrap(),
        RootAccess::Import,
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io"),
    );
    let one = |path: &str| run(&root, Principal::Agent, &p("source", path)).unwrap();
    let qif = one("qif/json/cmd/ok.json");
    assert_eq!(obj(&qif)["equal"], Str("1".into()));
    assert_eq!(obj(&obj(&files(&qif)[0])["metadata"])["qif_digest"], Str("kept".into()));
    let history = one("res/aqdef/in/history.dfq");
    let row = obj(&files(&history)[0]);
    assert_eq!(obj(&row["import_counts"])["results"], Str("100".into()));
    assert_eq!(obj(&row["metadata"])["stages"], Str("kept".into()));
    assert_eq!(obj(&row["metadata"])["actual"], Str("kept".into()));
    // The writer attributes its new DFQ file to itself, while the original
    // attribution still appears on each transcribed K0009 evidence note.
    assert_eq!(obj(&row["metadata"])["source_software"], Str("lost".into()));
    assert_eq!(row["roundtrip_equal"], Bool(false));
}

#[test]
fn dfq_preserves_literal_part_ids_and_sparse_reading_numbers() {
    let source = b"K0100 1\r\nK1001 P#42\r\nK1900 source_software=VendorC 2\r\nK2001/1 A\r\n\
                   K0001/1/7 2.5\r\nK0001/1/2 1.5\r\n";
    let mut budget = Budget::new(Principal::Script, &Default::default()).unwrap();
    let doc = Formats.read("results-aqdef", source, &mut budget).unwrap();
    let written = String::from_utf8(Formats.write(&doc, 4096).unwrap()).unwrap();
    for line in ["K1001 P#42", "K0001/1/2 1.5", "K0001/1/7 2.5"] {
        assert!(written.lines().any(|s| s == line), "missing {line} in {written}");
    }
}

const ANALYTIC: &str = include_str!("../../../fixtures/io/cad/step/geom/analytic_set.stp");
const CONTEXTS: &str = include_str!("../../../fixtures/io/cad/step/geom/contexts.stp");

#[test]
fn step_preserves_typed_entities_and_detects_coordinate_and_reference_loss() {
    let mut root = RootSet::new();
    root.insert(
        RootId::new("in").unwrap(),
        RootAccess::Import,
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step"),
    );
    let source = p("source", "geom/analytic_set.stp");
    let score = || run(&root, Principal::Script, &source).unwrap();
    let result = score();
    assert_eq!(to_canonical_bytes(&result).unwrap(), to_canonical_bytes(&score()).unwrap());
    assert_eq!(obj(&result)["roundtrip_score"], Str("1.0".into()));
    let row = obj(&files(&result)[0]);
    assert_eq!(obj(&row["import_counts"])["cartesian_point"], Str("6".into()));
    assert_eq!(obj(&row["import_counts"])["plane"], Str("2".into()));
    for field in ["schema", "units", "step_digest"] {
        assert_eq!(obj(&row["metadata"])[field], Str("kept".into()));
    }
    let altered = |writer| run_with(&Lossy(writer), &root, Principal::Script, &source).unwrap();
    let shifted = altered(|bytes| {
        let i = bytes.windows(7).position(|s| s == b"-3.25,7").ok_or("missing_point")?;
        bytes[i + 6] = b'8';
        Ok(())
    });
    let row = obj(&files(&shifted)[0]);
    assert_eq!(row["roundtrip_equal"], Bool(false));
    assert_eq!(row["max_coord_diff_m"], Num(0.001));
    let rewired = altered(|bytes| {
        let i = bytes.windows(7).position(|s| s == b"#1,#2,#").ok_or("missing_placement")?;
        bytes[i + 1] = b'5';
        Ok(())
    });
    let row = obj(&files(&rewired)[0]);
    assert_eq!(row["roundtrip_equal"], Bool(false));
    assert_eq!(row["max_coord_diff_m"], Num(0.));
    assert_eq!(obj(&row["metadata"])["step_digest"], Str("lost".into()));
    assert_eq!(obj(&row["metadata"])["file_name"], Str("kept".into()));
}

#[test]
fn step_normalisation_uses_context_units_and_ignores_lexical_variations() {
    let normal = |source: &str| {
        let mut b = Budget::new(Principal::Script, &Default::default()).unwrap();
        let doc = Formats.read("step", source.as_bytes(), &mut b).unwrap();
        Formats.normalise(&doc, &mut b).unwrap()
    };
    let original = normal(ANALYTIC);
    assert_eq!(original.coordinates[0], [12.5 * 0.001, -3.25 * 0.001, 7. * 0.001]);
    let alternate = ANALYTIC.replace("12.5,", " 1.250E+1,").replace("#4=AXIS", "#4 = axis");
    assert_eq!(original, normal(&alternate));
    // Make the fixture's shared placement exclusive to the millimetre
    // context, and give its unowned point to the inch context.
    let mixed = normal(&CONTEXTS.replace("(#11,#6)", "(#6,#7)"));
    assert_eq!(mixed.coordinates, [[0.001, 0.002, 0.003], [0.004, 0., 0.], [0.1016, 0., 0.], [0.1016, 0., 0.]]);
}

#[test]
fn step_checks_parser_limits_export_cap_and_bad_references() {
    for alias in ["STP", "step", "p21", "cad.step", "cad-step"] {
        assert_eq!(Formats.format(alias), Ok("step"));
    }
    let read = |src: &[u8], limits| {
        let mut b = Budget::new(Principal::Script, &limits).unwrap();
        Formats.read("step", src, &mut b)
    };
    for limits in [
        LimitRequest::default().elements(2),
        LimitRequest::default().depth(1),
        LimitRequest::default().alloc(64),
        LimitRequest::default().bytes(512),
    ] {
        assert_eq!(read(ANALYTIC.as_bytes(), limits).err(), Some("limit_exceeded"));
    }
    let doc = read(ANALYTIC.as_bytes(), Default::default()).unwrap();
    assert_eq!(Formats.write(&doc, 1).err(), Some("limit_exceeded"));
    let dangling = include_bytes!("../../../fixtures/io/cad/step/p21/dangling.stp");
    assert_eq!(read(dangling, Default::default()).err(), Some("dangling_reference"));
    let unitless = include_bytes!("../../../fixtures/io/cad/step/hdr/no_unit.stp");
    assert_eq!(read(unitless, Default::default()).err(), Some("unit_required"));
    assert_eq!(read(CONTEXTS.as_bytes(), Default::default()).err(), Some("unit_conflict"));
    let unsupported = include_bytes!("../../../fixtures/io/cad/step/hdr/ap209.stp");
    assert_eq!(read(unsupported, Default::default()).err(), Some("step_schema_unsupported"));
}
