//! Integration tests for `IO.QIF.GEN.FLAT` (AC-1..AC-7, cycle detection, identity tables,
//! and `fid-qif-ir` canonical JSON round-trip).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use fid_canon::{to_canonical_bytes, CValue};
use fid_qif_gen::flat::{encode_qif_ir, flatten_pinned, FlatError};
use fid_qif_gen::pin::PinnedSet;
use fid_qif_ir::{
    CountTarget, IrIdentityKind, IrMaxOccurs, IrOccurs, IrParticle, IrProcessContents, IrQName, SchemaIr, MAX_IR_BYTES,
};

const NS: &str = "http://example.org/qif-flat";

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif/gen/flat")
}

fn parse_fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif/gen/parse")
}

#[test]
fn ac1_extension_chain_flattens_base_before_derived_and_matches_golden_ir() {
    let pinned = PinnedSet::verify(&fixtures().join("ext_chain")).expect("verify ext_chain");
    let ir = flatten_pinned(&pinned).expect("flatten ext_chain");

    let (actual_bytes, digest) = encode_qif_ir(&ir).expect("encode qif-ir.json");
    let expected_bytes = fs::read(fixtures().join("ext_chain.ir.json")).expect("read ext_chain.ir.json");
    assert_eq!(
        String::from_utf8_lossy(&actual_bytes),
        String::from_utf8_lossy(&expected_bytes),
        "flattened ext_chain IR must match ext_chain.ir.json byte-for-byte"
    );

    // Round-trip through fid-qif-ir runtime decoder yields identical SchemaIr and SHA-256.
    let decoded = SchemaIr::from_json(&actual_bytes).expect("decode qif-ir.json");
    assert_eq!(decoded, ir);
    assert_eq!(decoded.digest().expect("digest"), digest);
}

#[test]
fn ac2_nested_anonymous_types_follow_fixed_naming_rule() {
    let pinned = PinnedSet::verify(&fixtures().join("anon")).expect("verify anon");
    let ir = flatten_pinned(&pinned).expect("flatten anon");

    let names_val =
        CValue::Obj(ir.names.iter().map(|(k, v)| (k.clone(), CValue::Str(v.clone()))).collect::<BTreeMap<_, _>>());
    let actual = to_canonical_bytes(&names_val).expect("canonical names");
    let expected = fs::read(fixtures().join("anon.names.json")).expect("read anon.names.json");
    assert_eq!(
        String::from_utf8_lossy(&actual),
        String::from_utf8_lossy(&expected),
        "anonymous type names must match anon.names.json"
    );
    assert_eq!(ir.types.len(), 2);
}

#[test]
fn ac3_colliding_anonymous_paths_fail_with_ir_name_collision_and_both_positions() {
    let pinned = PinnedSet::verify(&fixtures().join("collide")).expect("verify collide");
    let err = flatten_pinned(&pinned).expect_err("colliding anonymous paths must fail");
    assert_eq!(err.code(), "ir_name_collision");
    match err {
        FlatError::NameCollision { name, first, second } => {
            assert_eq!(name, format!("{{{NS}}}A_B_C_Anon"));
            assert_eq!(first.file, "collide.xsd");
            assert_eq!(second.file, "collide.xsd");
            assert_ne!(first.line, second.line, "must report both distinct source positions");
        }
        other => panic!("expected NameCollision, got {other:?}"),
    }
}

#[test]
fn ac4_substitution_group_lists_members_in_source_order_and_marks_abstract_head_non_instantiable() {
    let pinned = PinnedSet::verify(&fixtures().join("subst")).expect("verify subst");
    let ir = flatten_pinned(&pinned).expect("flatten subst");

    let head_key = format!("{{{NS}}}Shape");
    let head = ir.elements.get(&head_key).expect("Shape head must exist");
    assert!(head.is_abstract);
    assert!(!head.instantiable, "abstract head must never be offered as instantiable");

    let members = ir.substitution.get(&head_key).expect("substitution group entry for Shape");
    let expected = vec![
        IrQName::new(Some(NS.to_string()), "Circle"),
        IrQName::new(Some(NS.to_string()), "Plane"),
        IrQName::new(Some(NS.to_string()), "Cylinder"),
    ];
    assert_eq!(members, &expected, "members must be in exact source order");
}

#[test]
fn ac5_count_rules_link_repeated_child_and_reject_unlinked_count() {
    // Valid `n` attribute on list type links to repeated `Point` child.
    let pinned = PinnedSet::verify(&fixtures().join("counts")).expect("verify counts");
    let ir = flatten_pinned(&pinned).expect("flatten counts");
    assert_eq!(ir.count_rules.len(), 1);
    let rule = &ir.count_rules[0];
    assert_eq!(rule.owner_type, IrQName::new(Some(NS.to_string()), "PointListType"));
    assert_eq!(rule.attribute, IrQName::new(None, "n"));
    assert_eq!(rule.target, CountTarget::Element(IrQName::new(Some(NS.to_string()), "Point")));

    // Unmatched `count` attribute fails with `count_rules_unlinked` naming it.
    let bad_pinned = PinnedSet::verify(&fixtures().join("counts_bad")).expect("verify counts_bad");
    let err = flatten_pinned(&bad_pinned).expect_err("unlinked count must fail");
    assert_eq!(err.code(), "count_rules_unlinked");
    match err {
        FlatError::CountRulesUnlinked { unlinked } => {
            assert_eq!(unlinked.len(), 1);
            assert_eq!(unlinked[0].owner_type, IrQName::new(Some(NS.to_string()), "BrokenCountType"));
            assert_eq!(unlinked[0].attribute, IrQName::new(None, "count"));
            assert_eq!(unlinked[0].source.file, "counts_bad.xsd");
        }
        other => panic!("expected CountRulesUnlinked, got {other:?}"),
    }
}

#[test]
fn ac6_two_runs_in_different_working_dirs_yield_identical_qif_ir_sha256() {
    // Copy the multi-file QIF 3.0-shaped bundle into two separate temp directories and verify
    // byte-identical `qif-ir.json` and identical SHA-256 (REQ-IO.QIF.GEN.FLAT-005).
    let src = parse_fixtures().join("qif3_bundle");
    let base = std::env::temp_dir().join(format!("fid_qif_flat_ac6_{}", std::process::id()));
    let dir_a = base.join("workdir_alpha");
    let dir_b = base.join("nested/workdir_beta");
    let _ = fs::remove_dir_all(&base);
    copy_dir_all(&src, &dir_a);
    copy_dir_all(&src, &dir_b);

    let pinned_a = PinnedSet::verify(&dir_a).expect("verify bundle in dir_a");
    let pinned_b = PinnedSet::verify(&dir_b).expect("verify bundle in dir_b");
    let ir_a = flatten_pinned(&pinned_a).expect("flatten dir_a");
    let ir_b = flatten_pinned(&pinned_b).expect("flatten dir_b");

    let (bytes_a, digest_a) = encode_qif_ir(&ir_a).expect("encode dir_a");
    let (bytes_b, digest_b) = encode_qif_ir(&ir_b).expect("encode dir_b");
    assert_eq!(bytes_a, bytes_b, "qif-ir.json must be byte-identical across working directories");
    assert_eq!(digest_a, digest_b, "SHA-256 digest must match across working directories");

    // Verify bijective IR-name -> emit-name map (REQ-006).
    let unique_emits: std::collections::BTreeSet<&String> = ir_a.names.values().collect();
    assert_eq!(unique_emits.len(), ir_a.names.len(), "emit names must be strictly 1-to-1");
    assert_eq!(ir_a.names.len(), ir_a.types.len());

    // Round-trip decoded SchemaIr.
    let decoded = SchemaIr::from_json(&bytes_a).expect("decode qif3_bundle qif-ir.json");
    assert_eq!(decoded, ir_a);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn base_type_cycle_and_identity_tables_and_bounded_decoder() {
    // Base-type cycle fails with `ir_base_cycle`.
    let cyc_pinned = PinnedSet::verify(&fixtures().join("cycle")).expect("verify cycle");
    let err = flatten_pinned(&cyc_pinned).expect_err("cycle must fail");
    assert_eq!(err.code(), "ir_base_cycle");
    match err {
        FlatError::BaseCycle { cycle, .. } => {
            assert!(cycle.len() >= 3, "cycle should list closed loop, got {cycle:?}");
        }
        other => panic!("expected BaseCycle, got {other:?}"),
    }

    // Identity constraints (`key`, `keyref`, `unique`) compile into `identity` tables.
    let id_pinned = PinnedSet::verify(&fixtures().join("identity")).expect("verify identity");
    let id_ir = flatten_pinned(&id_pinned).expect("flatten identity");
    assert_eq!(id_ir.identity.len(), 3);
    let kinds: Vec<IrIdentityKind> = id_ir.identity.iter().map(|t| t.kind).collect();
    assert!(kinds.contains(&IrIdentityKind::Key));
    assert!(kinds.contains(&IrIdentityKind::Keyref));
    assert!(kinds.contains(&IrIdentityKind::Unique));

    // Bounded decoder rejects oversized input cleanly.
    let huge = vec![b' '; MAX_IR_BYTES + 1];
    assert!(SchemaIr::from_json(&huge).is_err());
}

/// Flattens one file holding `body` (target namespace `urn:t`), under a manifest that
/// lists `SigType` of the external namespace `urn:s`.
fn flatten_text(tag: &str, body: &str) -> Result<SchemaIr, FlatError> {
    use sha2::{Digest as _, Sha256};
    let sha = |b: &[u8]| {
        Sha256::digest(b).iter().fold(String::from("sha256:"), |mut s, x| {
            use std::fmt::Write as _;
            let _ = write!(s, "{x:02x}");
            s
        })
    };
    let dir = std::env::temp_dir().join(format!("fid_qif_flat_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let xsd = format!(
        r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:s="urn:s" xmlns:t="urn:t" targetNamespace="urn:t">
<xs:import namespace="urn:s" schemaLocation="http://example.org/s.xsd"/>
{body}
</xs:schema>"###
    );
    fs::write(dir.join("m.xsd"), &xsd).unwrap();
    fs::write(dir.join("L"), "L").unwrap();
    let manifest = format!(
        "manifest_version = 1\nlicence_path = \"L\"\nlicence_sha256 = \"{}\"\n[source]\nurl = \"u\"\nrev = \"r\"\n[[external]]\nnamespace = \"urn:s\"\nlocation = \"http://example.org/s.xsd\"\ntypes = [\"SigType\"]\n[[file]]\npath = \"m.xsd\"\nbytes = {}\nsha256 = \"{}\"\nrole = \"xsd\"\n",
        sha(b"L"),
        xsd.len(),
        sha(xsd.as_bytes()),
    );
    fs::write(dir.join("qif-xsd.manifest.toml"), manifest).unwrap();
    let out = flatten_pinned(&PinnedSet::verify(&dir).unwrap());
    let _ = fs::remove_dir_all(&dir);
    out
}

#[test]
fn wildcards_and_external_types_reach_the_ir_and_survive_json() {
    let ir = flatten_text(
        "any",
        r###"<xs:complexType name="C"><xs:sequence>
  <xs:element name="Sig" type="s:SigType"/>
  <xs:any namespace="##other" processContents="lax" minOccurs="0" maxOccurs="unbounded"/>
</xs:sequence></xs:complexType>"###,
    )
    .unwrap();

    let sig = IrQName::new(Some("urn:s".to_string()), "SigType");
    assert_eq!(ir.external_types, std::slice::from_ref(&sig));
    assert!(!ir.types.contains_key(&sig.canonical_key()), "nothing is known of an external type but its name");
    let items = &ir.types["{urn:t}C"].particles;
    assert!(matches!(&items[0], IrParticle::Element { ty, .. } if *ty == sig));
    let want = IrParticle::Any {
        namespace: "##other".to_string(),
        target_namespace: Some("urn:t".to_string()),
        process_contents: IrProcessContents::Lax,
        occurs: IrOccurs { min: 0, max: IrMaxOccurs::Unbounded },
    };
    assert_eq!(items[1], want);
    let (bytes, _) = encode_qif_ir(&ir).unwrap();
    assert_eq!(SchemaIr::from_json(&bytes).unwrap(), ir);

    // The decoder takes the list only as the encoder writes it.
    let text = String::from_utf8(bytes).unwrap();
    let list = r#""external_types":[{"local":"SigType","ns":"urn:s"}]"#;
    let one = r#"{"local":"SigType","ns":"urn:s"}"#;
    assert!(text.contains(list), "{text}");
    for bad in ["".to_string(), format!("{one},{one}"), r#"{"local":"C","ns":"urn:t"}"#.to_string()] {
        let changed = text.replace(list, &format!(r#""external_types":[{bad}]"#));
        assert!(SchemaIr::from_json(changed.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn a_count_links_by_structure_only_in_a_plain_list() {
    let n = r#"<xs:attribute name="n" type="xs:int"/>"#;
    let e = r#"<xs:element name="e" type="xs:int" maxOccurs="9"/>"#;
    let f = r#"<xs:element name="f" type="xs:int"/>"#;
    let one = |model: &str| format!(r#"<xs:complexType name="C">{model}{n}</xs:complexType>"#);
    // `D` extends `B`, which holds `base`, by `own`.
    let derived = |base: &str, own: &str| {
        format!(
            r#"<xs:complexType name="B"><xs:sequence>{base}</xs:sequence></xs:complexType>
<xs:complexType name="D"><xs:complexContent><xs:extension base="t:B"><xs:sequence>{own}</xs:sequence>{n}</xs:extension></xs:complexContent></xs:complexType>"#
        )
    };
    let refused = [
        ("other", one(&format!("<xs:sequence>{e}{f}</xs:sequence>"))),
        ("wild", one(&format!("<xs:sequence>{e}<xs:any/></xs:sequence>"))),
        ("wilds", one(&format!(r#"<xs:choice maxOccurs="unbounded">{f}<xs:any/></xs:choice>"#))),
        ("two", one(&format!("<xs:sequence>{e}{}</xs:sequence>", e.replace("\"e\"", "\"g\"")))),
        // Sequences or elements? Not stated.
        (
            "pairs",
            one(&format!(r#"<xs:sequence maxOccurs="unbounded">{f}{}</xs:sequence>"#, f.replace("\"f\"", "\"g\""))),
        ),
        (
            "pairs2",
            one(&format!(
                r#"<xs:choice maxOccurs="unbounded"><xs:sequence>{f}{}</xs:sequence></xs:choice>"#,
                f.replace("\"f\"", "\"g\"")
            )),
        ),
        // `B` drops `n`, so the `n` of `C` is a new one, and `C` has two repeated children.
        (
            "dropped",
            format!(
                r#"<xs:complexType name="A"><xs:sequence>{e}</xs:sequence>{n}</xs:complexType>
<xs:complexType name="B"><xs:complexContent><xs:restriction base="t:A"><xs:sequence>{e}</xs:sequence><xs:attribute name="n" use="prohibited"/></xs:restriction></xs:complexContent></xs:complexType>
<xs:complexType name="C"><xs:complexContent><xs:extension base="t:B"><xs:sequence>{}</xs:sequence>{n}</xs:extension></xs:complexContent></xs:complexType>"#,
                e.replace("\"e\"", "\"g\"")
            ),
        ),
        // The repeated child is inherited and the type adds another.
        ("inherited", derived(e, f)),
    ];
    for (tag, body) in refused {
        let err = flatten_text(tag, &body).expect_err(tag);
        assert_eq!(err.code(), "count_rules_unlinked", "{tag}");
    }
    for (tag, body) in [("plain", one(&format!("<xs:sequence>{e}</xs:sequence>"))), ("added", derived(f, e))] {
        let rules = flatten_text(tag, &body).unwrap().count_rules;
        assert_eq!(rules.len(), 1, "{tag}");
        assert_eq!(rules[0].target, CountTarget::Element(IrQName::new(None, "e")), "{tag}");
    }
}

#[test]
fn a_count_of_note_names_the_child_and_is_inherited() {
    let note = |doc: &str| {
        format!(
            r#"<xs:attribute name="size" type="xs:int"><xs:annotation><xs:documentation>{doc}</xs:documentation></xs:annotation></xs:attribute>"#
        )
    };
    let model = r#"<xs:sequence><xs:element name="e" type="xs:int" maxOccurs="9"/><xs:element name="f" type="xs:int"/></xs:sequence>"#;
    // `B` declares `size` again without the note.
    let body = format!(
        r#"<xs:complexType name="A">{model}{}</xs:complexType>
<xs:complexType name="B"><xs:complexContent><xs:restriction base="t:A">{model}<xs:attribute name="size" type="xs:int" use="required"/></xs:restriction></xs:complexContent></xs:complexType>"#,
        note("count-of:e")
    );
    let rules = flatten_text("note", &body).unwrap().count_rules;
    assert_eq!(rules.len(), 2);
    assert!(rules.iter().all(|r| r.target == CountTarget::Element(IrQName::new(None, "e"))));
    // Plain prose is not a note.
    let prose = format!(r#"<xs:complexType name="A">{model}{}</xs:complexType>"#, note("What it counts: the items"));
    assert!(flatten_text("prose", &prose).unwrap().count_rules.is_empty());
    let wrong = format!(r#"<xs:complexType name="A">{model}{}</xs:complexType>"#, note("count-of:f"));
    assert_eq!(flatten_text("wrong", &wrong).unwrap_err().code(), "count_rules_unlinked");
}

#[test]
fn ac6_real_qif3_set_flattens_deterministically() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xsd/qif3");
    let pinned = PinnedSet::verify(&dir).expect("real QIF 3.0 pinned set must verify");
    let ir1 = flatten_pinned(&pinned).expect("first flatten");
    let ir2 = flatten_pinned(&pinned).expect("second flatten");
    let (_, d1) = encode_qif_ir(&ir1).expect("encode 1");
    let (_, d2) = encode_qif_ir(&ir2).expect("encode 2");
    assert_eq!(d1, d2);
}

#[test]
fn ac7_every_count_attribute_of_the_real_set_is_linked() {
    use fid_qif_gen::counts::{QIF3_NS, QIF3_RULES};
    use fid_qif_ir::CountedSize;
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xsd/qif3");
    let ir = flatten_pinned(&PinnedSet::verify(&dir).unwrap()).unwrap();
    assert_eq!(ir.count_rules.len(), 229);
    let q = |l: &str| IrQName::new(Some(QIF3_NS.to_string()), l);
    let target = |ty: &str| {
        let found: Vec<_> = ir.count_rules.iter().filter(|r| r.owner_type == q(ty)).collect();
        assert_eq!(found.len(), 1, "{ty}");
        &found[0].target
    };
    // Every table row written out a second time, so a slip in the table shows.
    let units = "AreaUnit AngularUnit ForceUnit LinearUnit MassUnit PressureUnit SpeedUnit TemperatureUnit TimeUnit";
    let by_unit = |suffix: &str| {
        ["Linear", "Angular", "Area", "Force", "Mass", "Pressure", "Speed", "Temperature", "Time", "UserDefinedUnit"]
            .map(|q| format!("{q}{suffix}"))
            .join(" ")
    };
    let expected: [(&str, String); 25] = [
        ("AbsoluteLimitsByUnitType", by_unit("Limit")),
        ("AbsoluteMeasurementsByUnitType", by_unit("Measurement")),
        ("AlignmentOperationsType", "AlignmentOperation".into()),
        ("ArrayBinaryType", "bytes @sizeElement".into()),
        ("ArrayDoubleType", "text*1".into()),
        ("ArrayI2Type", "text*2".into()),
        ("ArrayI3Type", "text*3".into()),
        ("ArrayIntType", "text*1".into()),
        ("ArrayNaturalType", "text*1".into()),
        ("ArrayPoint2dType", "text*2".into()),
        ("ArrayPointType", "text*3".into()),
        ("ArrayUnitVectorType", "text*3".into()),
        ("ArrayUnsignedByteType", "text*1".into()),
        ("BestFitAlignmentOperationType", "BaseFeature".into()),
        ("BinaryDataType", "bytes".into()),
        ("CompoundDatumType", "Datum".into()),
        ("CriteriaByUnitType", by_unit("Criterion")),
        ("DegreesOfFreedomType", "DegreeOfFreedom ISODegreeOfFreedom".into()),
        ("FunctionDiscreteType", "DomainValues*1 RangeValues*1".into()),
        ("IfThenElseFeatureRulesType", "IfThenFeatureRule Else".into()),
        ("ListQIFReferenceType", "Ids*1 XIds*1".into()),
        ("MaxFeatureRulesType", "IfThenFeatureRule Else".into()),
        (
            "MeasuredPointSetType",
            "Points*3 BinaryPoints@count*3 Normals*3 BinaryNormals@count*3 Compensations*1 BinaryCompensated@count*1 \
             ProbeRadii*1 BinaryProbeRadii@count*1 SensorIds@n*1 BinarySensorIds/Ids@count*1 \
             BinarySensorIds/XIds@count*1 TipIds@n*1 BinaryTipIds/Ids@count*1 BinaryTipIds/XIds@count*1 \
             MeasurePointNominalIds@n*1 BinaryMeasurePointNominalIds/Ids@count*1 \
             BinaryMeasurePointNominalIds/XIds@count*1 TimeStamps*1 Quality*1 BinaryQuality@count*1 Deviations*1 \
             BinaryDeviations@count*1 Colors*3 BinaryColors@count*3"
                .into(),
        ),
        ("OtherUnitsType", units.into()),
        ("RulesUnitsType", units.into()),
    ];
    let join = |names: &[IrQName], by: &str| names.iter().map(|n| n.local.as_str()).collect::<Vec<_>>().join(by);
    let shown = |t: &CountTarget| match t {
        CountTarget::Children(names) => join(names, " "),
        CountTarget::Text { per } => format!("text*{per}"),
        CountTarget::Bytes { size_attribute: None } => "bytes".to_string(),
        CountTarget::Bytes { size_attribute: Some(a) } => format!("bytes @{}", a.local),
        CountTarget::Sizes(sizes) => {
            let one = |s: &CountedSize| {
                let at = s.attribute.as_ref().map(|a| format!("@{}", a.local)).unwrap_or_default();
                format!("{}{at}*{}", join(&s.path, "/"), s.per)
            };
            sizes.iter().map(one).collect::<Vec<_>>().join(" ")
        }
        CountTarget::Element(_) | CountTarget::Choice(_) => "by structure".to_string(),
    };
    for (ty, want) in &expected {
        assert_eq!(shown(target(ty)), *want, "{ty}");
    }
    assert!(QIF3_RULES.iter().map(|r| r.0).eq(expected.iter().map(|e| e.0)), "one row a type, sorted");
    let by_structure = ir.count_rules.iter().filter(|r| shown(&r.target) == "by structure").count();
    assert_eq!(by_structure, 200);
    // No element is called `AlignmentOperation`: documents hold the members of its group.
    let head = q("AlignmentOperation").canonical_key();
    assert!(ir.elements[&head].is_abstract && ir.substitution[&head].len() == 8);

    // A type takes the meaning of an inherited attribute from where it is declared.
    for (ty, base) in [
        ("AngleFunctionDiscreteType", "FunctionDiscreteType"),
        ("LengthFunctionDiscreteType", "FunctionDiscreteType"),
        ("ListQIFReferenceFullType", "ListQIFReferenceType"),
        ("PolyLineType", "ArrayPointType"),
    ] {
        assert_eq!(target(ty), target(base), "{ty}");
    }

    let (bytes, _) = encode_qif_ir(&ir).unwrap();
    assert_eq!(SchemaIr::from_json(&bytes).unwrap(), ir);
    // Rules that could never be checked: no size per item, no name, no path, no list.
    let text = String::from_utf8(bytes).unwrap();
    let name = |l: &str| format!(r#"{{"local":"{l}","ns":"{QIF3_NS}"}}"#);
    let members = format!(r#""members":[{},{}]"#, name("IfThenFeatureRule"), name("Else"));
    let path = format!(r#""path":[{}]"#, name("DomainValues"));
    let long = format!(r#""path":[{0},{0},{0}]"#, name("DomainValues"));
    let end = r#""per":"1"}]"#;
    let sizes = text.find(r#""sizes":["#).map(|i| &text[i..i + text[i..].find(end).unwrap() + end.len()]).unwrap();
    for (from, to) in [
        (r#""kind":"text","per":"3""#, r#""kind":"text","per":"0""#),
        (&members, r#""members":[]"#),
        (&path, r#""path":[]"#),
        (&path, &long),
        (sizes, r#""sizes":[]"#),
    ] {
        let changed = text.replacen(from, to, 1);
        assert_ne!(changed, text, "{from}");
        assert!(SchemaIr::from_json(changed.as_bytes()).is_err(), "{from}");
    }
}

fn copy_dir_all(src: &std::path::Path, dst: &std::path::Path) {
    fs::create_dir_all(dst).expect("mkdir");
    for entry in fs::read_dir(src).expect("read_dir") {
        let entry = entry.expect("entry");
        let ty = entry.file_type().expect("file_type");
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy");
        }
    }
}
