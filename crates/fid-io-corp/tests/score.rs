//! The binary/ASCII source cubes were made outside the readers under test.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use fid_canon::{
    to_canonical_bytes,
    CValue::{self, Arr, Bool, Num, Obj, Str},
};
use fid_io_corp::score::*;
use fid_io_reg::{Budget, Principal, RootAccess, RootId, RootSet};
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
struct Lossy;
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
        // First float of vertex 3 of facet 1, one ULP at x = 1 m.
        *bytes.get_mut(84 + 12 + 2 * 12).ok_or("truncated_file")? ^= 1;
        Ok(bytes)
    }
}
#[test]
fn one_changed_bit_is_visible() {
    let value = run_with(&Lossy, &roots(), Principal::Script, &p("manifest", "stl.toml")).unwrap();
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
