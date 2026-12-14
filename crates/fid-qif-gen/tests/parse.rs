//! Integration tests for `IO.QIF.GEN.PARSE` (AC-1..AC-7 and error paths).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_io_reg::LimitRequest;
use fid_qif_gen::parse::{
    parse_pinned, parse_pinned_with_limits, ComplexContentModel, Decl, MaxOccurs, ParseError, Particle,
    ProcessContents, QName, RawIr, RefKind,
};
use fid_qif_gen::pin::{PinError, PinnedSet};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("io")
        .join("qif")
        .join("gen")
        .join("parse")
}

#[test]
fn ac1_constructs_matches_golden_ir_json() {
    let dir = fixtures().join("constructs");
    let pinned = PinnedSet::verify(&dir).expect("constructs manifest should verify");
    let ir = parse_pinned(&pinned).expect("constructs.xsd should parse");

    let counts = ir.top_level_counts();
    assert_eq!(counts.simple_types, 9);
    assert_eq!(counts.attributes, 1);
    assert_eq!(counts.attribute_groups, 1);
    assert_eq!(counts.groups, 1);
    assert_eq!(counts.complex_types, 6);
    assert_eq!(counts.elements, 4);
    assert_eq!(counts.total, 22);

    let actual = ir.to_canonical_json();
    let expected = fs::read(fixtures().join("constructs.ir.json")).expect("read constructs.ir.json");
    assert_eq!(
        String::from_utf8_lossy(&actual),
        String::from_utf8_lossy(&expected),
        "canonical IR JSON must match golden constructs.ir.json byte-for-byte"
    );

    // Determinism (REQ-IO.QIF.GEN.PARSE-006): two independent runs yield identical IR and bytes.
    let ir2 = parse_pinned(&pinned).expect("second run should parse");
    assert_eq!(ir, ir2);
    assert_eq!(actual, ir2.to_canonical_json());
}

#[test]
fn ac2_redefine_fails_xsd_construct_unsupported_with_file_and_line() {
    let dir = fixtures().join("redefine");
    let pinned = PinnedSet::verify(&dir).expect("redefine manifest should verify");
    let err = parse_pinned(&pinned).expect_err("xs:redefine must fail");

    assert_eq!(err.code(), "xsd_construct_unsupported");
    match err {
        ParseError::UnsupportedConstruct { construct, pos } => {
            assert_eq!(construct, "xs:redefine");
            assert_eq!(pos.file.as_str(), "redefine.xsd");
            assert_eq!(pos.line, 5);
            assert!(pos.col >= 1);
        }
        other => panic!("expected UnsupportedConstruct, got {other:?}"),
    }
}

#[test]
fn ac3_dangling_type_ref_fails_xsd_unresolved_ref() {
    let dir = fixtures().join("dangling");
    let pinned = PinnedSet::verify(&dir).expect("dangling manifest should verify");
    let err = parse_pinned(&pinned).expect_err("dangling type ref must fail");

    assert_eq!(err.code(), "xsd_unresolved_ref");
    match err {
        ParseError::UnresolvedRef { kind, name, pos } => {
            assert_eq!(kind, RefKind::Type);
            assert_eq!(name, "{urn:fid:test:dangling}Missing");
            assert_eq!(pos.file.as_str(), "dangling.xsd");
            assert_eq!(pos.line, 6);
        }
        other => panic!("expected UnresolvedRef, got {other:?}"),
    }
}

#[test]
fn ac4_mutual_include_cycle_processes_each_file_once() {
    let dir = fixtures().join("cycle");
    let pinned = PinnedSet::verify(&dir).expect("cycle manifest should verify");
    let ir = parse_pinned(&pinned).expect("mutual include cycle must succeed");

    let file_names: Vec<&str> = ir.files.iter().map(|f| f.as_str()).collect();
    assert_eq!(file_names, vec!["a.xsd", "b.xsd"]);
    let counts = ir.top_level_counts();
    assert_eq!(counts.complex_types, 2);
    assert_eq!(counts.elements, 1);
    assert_eq!(counts.total, 3);
}

#[test]
fn ac5_doctype_fails_xml_forbidden_construct() {
    let dir = fixtures().join("doctype");
    let pinned = PinnedSet::verify(&dir).expect("doctype manifest should verify");
    let err = parse_pinned(&pinned).expect_err("DOCTYPE must fail");

    assert_eq!(err.code(), "xml_forbidden_construct");
    match err {
        ParseError::ForbiddenXml { detail, pos } => {
            assert_eq!(detail, "doctype");
            assert_eq!(pos.file.as_str(), "doctype.xsd");
            assert_eq!(pos.line, 2);
        }
        other => panic!("expected ForbiddenXml, got {other:?}"),
    }
}

#[test]
fn ac6_multi_file_qif3_bundle_matches_independent_counts() {
    let dir = fixtures().join("qif3_bundle");
    let pinned = PinnedSet::verify(&dir).expect("qif3_bundle manifest should verify");
    let ir = parse_pinned(&pinned).expect("qif3_bundle must parse");

    assert_independent_counts(&ir, "qif3-counts.json");
    assert_eq!(
        ir.files.iter().map(|f| f.as_str()).collect::<Vec<_>>(),
        vec![
            "QIFDocument.xsd",
            "QIFLibrary/Characteristics.xsd",
            "QIFLibrary/Features.xsd",
            "QIFLibrary/Primitives.xsd",
            "QIFLibrary/Units.xsd",
        ]
    );
}

#[test]
fn unpinned_include_is_refused() {
    let dir = fixtures().join("unpinned_include");
    let pinned = PinnedSet::verify(&dir).expect("unpinned_include manifest should verify");
    let err = parse_pinned(&pinned).expect_err("unpinned include must fail");

    assert_eq!(err.code(), "xsd_unpinned_reference");
    assert!(matches!(err, ParseError::Pin(PinError::UnpinnedReference { .. })));
}

#[test]
fn tightened_byte_limit_fails_limit_exceeded() {
    let dir = fixtures().join("constructs");
    let pinned = PinnedSet::verify(&dir).expect("constructs manifest should verify");
    let tiny = LimitRequest::default().bytes(64);
    let err = parse_pinned_with_limits(&pinned, &tiny).expect_err("64-byte budget must fail");
    assert_eq!(err.code(), "limit_exceeded");
}

#[test]
fn unsupported_attribute_and_any_attribute_are_refused() {
    let tmp = std::env::temp_dir().join(format!("fid_qif_gen_parse_unsup_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let xsd = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" targetNamespace=\"urn:t\">\n",
        "  <xs:complexType name=\"Wild\">\n",
        "    <xs:sequence/>\n",
        "    <xs:anyAttribute/>\n",
        "  </xs:complexType>\n",
        "</xs:schema>\n",
    );
    write_pinned_single(&tmp, "wild.xsd", xsd);
    let pinned = PinnedSet::verify(&tmp).expect("verify temp pin");
    let err = parse_pinned(&pinned).expect_err("xs:anyAttribute must fail");
    assert_eq!(err.code(), "xsd_construct_unsupported");
    match err {
        ParseError::UnsupportedConstruct { construct, pos } => {
            assert_eq!(construct, "xs:anyAttribute");
            assert_eq!(pos.file.as_str(), "wild.xsd");
            assert_eq!(pos.line, 5);
        }
        other => panic!("expected UnsupportedConstruct, got {other:?}"),
    }

    let bad_attr_xsd = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" targetNamespace=\"urn:t\">\n",
        "  <xs:complexType name=\"Bad\" block=\"restriction\"/>\n",
        "</xs:schema>\n",
    );
    write_pinned_single(&tmp, "wild.xsd", bad_attr_xsd);
    let pinned = PinnedSet::verify(&tmp).expect("verify temp pin 2");
    let err = parse_pinned(&pinned).expect_err("unknown attr must fail");
    assert_eq!(err.code(), "xsd_construct_unsupported");
    match err {
        ParseError::UnsupportedConstruct { construct, pos } => {
            assert_eq!(construct, "xs:complexType/@block");
            assert_eq!(pos.line, 3);
        }
        other => panic!("expected UnsupportedConstruct, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn unresolved_group_attrgroup_keyref_and_substitution_group_fail_in_source_order() {
    let tmp = std::env::temp_dir().join(format!("fid_qif_gen_parse_refs_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let cases: &[(&str, RefKind, &str)] = &[
        (
            concat!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:t=\"urn:t\" targetNamespace=\"urn:t\">\n",
                "  <xs:complexType name=\"C\"><xs:group ref=\"t:NoGroup\"/></xs:complexType>\n",
                "</xs:schema>\n",
            ),
            RefKind::Group,
            "{urn:t}NoGroup",
        ),
        (
            concat!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:t=\"urn:t\" targetNamespace=\"urn:t\">\n",
                "  <xs:complexType name=\"C\"><xs:attributeGroup ref=\"t:NoAG\"/></xs:complexType>\n",
                "</xs:schema>\n",
            ),
            RefKind::AttributeGroup,
            "{urn:t}NoAG",
        ),
        (
            concat!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:t=\"urn:t\" targetNamespace=\"urn:t\">\n",
                "  <xs:element name=\"Sub\" type=\"xs:string\" substitutionGroup=\"t:NoHead\"/>\n",
                "</xs:schema>\n",
            ),
            RefKind::Element,
            "{urn:t}NoHead",
        ),
        (
            concat!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:t=\"urn:t\" targetNamespace=\"urn:t\">\n",
                "  <xs:element name=\"Root\" type=\"xs:string\">\n",
                "    <xs:keyref name=\"K\" refer=\"t:NoKey\">\n",
                "      <xs:selector xpath=\"t:X\"/>\n",
                "      <xs:field xpath=\"@id\"/>\n",
                "    </xs:keyref>\n",
                "  </xs:element>\n",
                "</xs:schema>\n",
            ),
            RefKind::IdentityKey,
            "{urn:t}NoKey",
        ),
    ];

    for (xsd, expected_kind, expected_name) in cases {
        write_pinned_single(&tmp, "case.xsd", xsd);
        let pinned = PinnedSet::verify(&tmp).expect("verify temp pin");
        let err = parse_pinned(&pinned).expect_err("unresolved ref must fail");
        assert_eq!(err.code(), "xsd_unresolved_ref");
        match err {
            ParseError::UnresolvedRef { kind, name, .. } => {
                assert_eq!(kind, *expected_kind);
                assert_eq!(name, *expected_name);
            }
            other => panic!("expected UnresolvedRef, got {other:?}"),
        }
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn first_unresolved_ref_in_source_order_is_reported() {
    let tmp = std::env::temp_dir().join(format!("fid_qif_gen_parse_order_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let xsd = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:t=\"urn:t\" targetNamespace=\"urn:t\">\n",
        "  <xs:element name=\"First\" type=\"t:MissingOne\"/>\n",
        "  <xs:element name=\"Second\" type=\"t:MissingTwo\"/>\n",
        "</xs:schema>\n",
    );
    write_pinned_single(&tmp, "order.xsd", xsd);
    let pinned = PinnedSet::verify(&tmp).expect("verify temp pin");
    let err = parse_pinned(&pinned).expect_err("must fail on first missing ref");
    assert_eq!(err.code(), "xsd_unresolved_ref");
    match err {
        ParseError::UnresolvedRef { kind, name, pos } => {
            assert_eq!(kind, RefKind::Type);
            assert_eq!(name, "{urn:t}MissingOne");
            assert_eq!(pos.line, 3);
        }
        other => panic!("expected UnresolvedRef, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn malformed_and_xinclude_fail_with_stable_codes() {
    let tmp = std::env::temp_dir().join(format!("fid_qif_gen_parse_mal_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let bad_occurs = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" targetNamespace=\"urn:t\">\n",
        "  <xs:complexType name=\"C\">\n",
        "    <xs:sequence>\n",
        "      <xs:element name=\"A\" type=\"xs:string\" minOccurs=\"3\" maxOccurs=\"2\"/>\n",
        "    </xs:sequence>\n",
        "  </xs:complexType>\n",
        "</xs:schema>\n",
    );
    write_pinned_single(&tmp, "bad.xsd", bad_occurs);
    let pinned = PinnedSet::verify(&tmp).expect("verify bad.xsd");
    let err = parse_pinned(&pinned).expect_err("minOccurs > maxOccurs must fail");
    assert_eq!(err.code(), "malformed");
    assert_eq!(err.pos().map(|p| p.line), Some(5));

    let xinclude = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:xi=\"http://www.w3.org/2001/XInclude\">\n",
        "  <xi:include href=\"other.xsd\"/>\n",
        "</xs:schema>\n",
    );
    write_pinned_single(&tmp, "bad.xsd", xinclude);
    let pinned = PinnedSet::verify(&tmp).expect("verify xinclude");
    let err = parse_pinned(&pinned).expect_err("XInclude must fail");
    assert_eq!(err.code(), "xml_forbidden_construct");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn ac6_real_qif3_set_parses() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("xsd/qif3");
    let pinned = PinnedSet::verify(&dir).expect("real QIF 3.0 pinned set must verify");
    let ir = parse_pinned(&pinned).expect("real QIF 3.0 pinned set must parse");
    assert_eq!(ir.files.len(), 22);
    assert_independent_counts(&ir, "qif3-real-counts.json");
    let signature = QName::new(Some("http://www.w3.org/2000/09/xmldsig#".to_string()), "SignatureType");
    assert_eq!(ir.external_types, [signature]);
}

/// Compares the IR with a counts file written by `count_decls.py`, which shares no code with the
/// parser: top-level declarations by kind, and schema elements at every depth.
fn assert_independent_counts(ir: &RawIr, file: &str) {
    let expected = fid_canon::parse(&fs::read(fixtures().join(file)).expect("read counts")).expect("counts are JSON");
    let field = |v: &CValue, key: &str| match v {
        CValue::Obj(m) => m.get(key).cloned().unwrap_or(CValue::Null),
        _ => CValue::Null,
    };
    let n = |v: &CValue| match v {
        CValue::Num(x) => *x as usize,
        other => panic!("{file}: not a count: {other:?}"),
    };
    let c = ir.top_level_counts();
    let counts = [
        ("attribute_groups", c.attribute_groups),
        ("attributes", c.attributes),
        ("complex_types", c.complex_types),
        ("elements", c.elements),
        ("groups", c.groups),
        ("simple_types", c.simple_types),
        ("total", c.total),
    ];
    for (key, got) in counts {
        assert_eq!(got, n(&field(&field(&expected, "counts"), key)), "{file}: counts.{key}");
    }
    let mut kinds = BTreeMap::new();
    count_kinds(&ir.to_cvalue(), &mut kinds);
    let sum = |names: &[&str]| names.iter().map(|k| kinds.get(*k).copied().unwrap_or(0)).sum::<usize>();
    let nodes = [
        ("any", sum(&["any"])),
        ("attribute", sum(&["attribute", "decl", "ref"])),
        ("choice", sum(&["choice"])),
        ("complexType", sum(&["complex_type", "inline_complex"])),
        ("element", sum(&["element", "element_ref"])),
        ("enumeration", sum(&["enumeration"])),
        ("key", sum(&["key"])),
        ("keyref", sum(&["keyref"])),
        ("sequence", sum(&["sequence"])),
        ("simpleType", sum(&["list", "restriction", "union"])),
        ("unique", sum(&["unique"])),
    ];
    let facets = [
        "fractionDigits",
        "length",
        "maxExclusive",
        "maxInclusive",
        "maxLength",
        "minExclusive",
        "minInclusive",
        "minLength",
        "pattern",
        "totalDigits",
        "whiteSpace",
    ];
    let want = field(&expected, "nodes");
    for key in facets {
        assert_eq!(sum(&[key]), n(&field(&want, key)), "{file}: nodes.{key}");
    }
    for (key, got) in nodes {
        assert_eq!(got, n(&field(&want, key)), "{file}: nodes.{key}");
    }
    // The IR writes both kinds of group reference as `group_ref`.
    let groups = n(&field(&want, "group")) + n(&field(&want, "attributeGroup"));
    assert_eq!(sum(&["attribute_group", "group", "group_ref"]), groups, "{file}: groups and attribute groups");
}

fn count_kinds(v: &CValue, out: &mut BTreeMap<String, usize>) {
    match v {
        CValue::Arr(items) => items.iter().for_each(|i| count_kinds(i, out)),
        CValue::Obj(m) => {
            if let Some(CValue::Str(kind)) = m.get("kind") {
                *out.entry(kind.clone()).or_insert(0) += 1;
            }
            m.values().for_each(|i| count_kinds(i, out));
        }
        _ => {}
    }
}

const SIG_NS: &str = "urn:sig";
const SIG_AT: &str = "http://example.org/sig.xsd";

/// Parses one file that imports `SIG_NS` from `location` and holds `body`, under a manifest that
/// lists `SIG_AT` as external with the type `SigType`.
fn parse_with_external(tag: &str, location: &str, body: &str) -> Result<RawIr, ParseError> {
    parse_external_schema(tag, "targetNamespace=\"urn:t\"", location, body)
}

fn parse_external_schema(tag: &str, target: &str, location: &str, body: &str) -> Result<RawIr, ParseError> {
    let tmp = std::env::temp_dir().join(format!("fid_qif_gen_parse_ext_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");
    let xsd = format!(
        "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" xmlns:s=\"{SIG_NS}\" {target}>\n<xs:import namespace=\"{SIG_NS}\" schemaLocation=\"{location}\"/>\n{body}\n</xs:schema>\n"
    );
    write_pinned_single(&tmp, "m.xsd", &xsd);
    let path = tmp.join("qif-xsd.manifest.toml");
    let text = fs::read_to_string(&path).unwrap();
    let row = format!("\n[[external]]\nnamespace = \"{SIG_NS}\"\nlocation = \"{SIG_AT}\"\ntypes = [\"SigType\"]\n");
    fs::write(&path, text + &row).unwrap();
    let pinned = PinnedSet::verify(&tmp).expect("verify");
    let out = parse_pinned(&pinned);
    let _ = fs::remove_dir_all(&tmp);
    out
}

#[test]
fn external_types_are_names_only_and_only_as_element_types() {
    let ir = parse_with_external("ok", SIG_AT, "<xs:element name=\"Signature\" type=\"s:SigType\"/>").unwrap();
    assert_eq!(ir.external_types, [QName::new(Some(SIG_NS.to_string()), "SigType")]);

    // Another type of that schema, or the listed type where its content would be needed.
    let refused = [
        ("other", "<xs:element name=\"E\" type=\"s:Other\"/>"),
        (
            "base",
            "<xs:complexType name=\"C\"><xs:complexContent><xs:extension base=\"s:SigType\"/></xs:complexContent></xs:complexType>",
        ),
        ("attr", "<xs:attribute name=\"a\" type=\"s:SigType\"/>"),
        ("item", "<xs:simpleType name=\"L\"><xs:list itemType=\"s:SigType\"/></xs:simpleType>"),
        ("member", "<xs:simpleType name=\"U\"><xs:union memberTypes=\"s:SigType xs:int\"/></xs:simpleType>"),
    ];
    for (tag, body) in refused {
        let err = parse_with_external(tag, SIG_AT, body).expect_err(tag);
        assert_eq!(err.code(), "xsd_unresolved_ref", "{tag}");
        assert_eq!(err.pos().map(|p| p.line), Some(3), "{tag}");
    }

    // A value of a type whose content is unknown cannot be checked.
    for (tag, attr) in [("default", "default"), ("fixed", "fixed")] {
        let body = format!("<xs:element name=\"E\" type=\"s:SigType\" {attr}=\"x\"/>");
        let err = parse_with_external(tag, SIG_AT, &body).expect_err(tag);
        assert_eq!(err.code(), "xsd_construct_unsupported", "{tag}");
    }

    // Only what the files use is listed, not all that the manifest allows.
    let unused = parse_with_external("unused", SIG_AT, "<xs:element name=\"E\" type=\"xs:int\"/>").unwrap();
    assert!(unused.external_types.is_empty());

    // A namespace that the set declares itself cannot also be external.
    let own = format!("targetNamespace=\"{SIG_NS}\"");
    let err = parse_external_schema("own", &own, SIG_AT, "").expect_err("own namespace");
    assert_eq!(err.code(), "malformed");

    // The same namespace from an address the manifest does not name.
    let err = parse_with_external("addr", "http://example.org/other.xsd", "").expect_err("other address");
    assert_eq!(err.code(), "xsd_unpinned_reference");
}

#[test]
fn any_keeps_namespace_process_contents_and_bounds() {
    let parse = |tag: &str, any: &str| {
        let body = format!("<xs:complexType name=\"C\"><xs:sequence>{any}</xs:sequence></xs:complexType>");
        parse_with_external(tag, SIG_AT, &body)
    };
    let cases = [
        ("a1", "<xs:any/>", "##any", ProcessContents::Strict, 1, MaxOccurs::Bounded(1)),
        (
            "a2",
            "<xs:any namespace=\"##other\" processContents=\"lax\" minOccurs=\"0\" maxOccurs=\"unbounded\"/>",
            "##other",
            ProcessContents::Lax,
            0,
            MaxOccurs::Unbounded,
        ),
        (
            "a3",
            "<xs:any namespace=\" ##local  urn:x \" processContents=\"skip\"/>",
            "##local urn:x",
            ProcessContents::Skip,
            1,
            MaxOccurs::Bounded(1),
        ),
    ];
    for (tag, any, ns, want, min, max) in cases {
        let ir = parse(tag, any).unwrap();
        let Decl::ComplexType(ct) = &ir.decls[0] else { panic!("{tag}: no complex type") };
        let ComplexContentModel::Direct { particle: Some(p), .. } = &ct.content else { panic!("{tag}: no particle") };
        let Particle::Sequence { items, .. } = &**p else { panic!("{tag}: no sequence") };
        let Particle::Any { namespace, process, occurs, .. } = &items[0] else { panic!("{tag}: no wildcard") };
        assert_eq!((namespace.as_str(), *process, occurs.min, occurs.max), (ns, want, min, max), "{tag}");
    }
    for (tag, any) in [
        ("b1", "<xs:any namespace=\"##nope\"/>"),
        ("b2", "<xs:any namespace=\"##any urn:x\"/>"),
        ("b3", "<xs:any processContents=\"loose\"/>"),
    ] {
        assert_eq!(parse(tag, any).expect_err(tag).code(), "malformed", "{tag}");
    }
    let in_all = "<xs:complexType name=\"C\"><xs:all><xs:any/></xs:all></xs:complexType>";
    let err = parse_with_external("all", SIG_AT, in_all).expect_err("xs:any in xs:all");
    assert_eq!(err.code(), "xsd_construct_unsupported");
}

fn write_pinned_single(dir: &std::path::Path, filename: &str, xsd: &str) {
    let lic = b"Synthetic test licence.\n";
    let xsd_bytes = xsd.as_bytes();
    fs::write(dir.join("LICENSE.txt"), lic).expect("write licence");
    fs::write(dir.join(filename), xsd_bytes).expect("write xsd");
    let manifest = format!(
        "manifest_version = 1\nlicence_path = \"LICENSE.txt\"\nlicence_sha256 = \"{}\"\n\n[source]\nurl = \"https://example.org/test.git\"\nrev = \"2222222222222222222222222222222222222222\"\n\n[[file]]\npath = \"{filename}\"\nbytes = {}\nsha256 = \"{}\"\nrole = \"xsd\"\n",
        sha256_hex(lic),
        xsd_bytes.len(),
        sha256_hex(xsd_bytes),
    );
    fs::write(dir.join("qif-xsd.manifest.toml"), manifest).expect("write manifest");
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::from("sha256:");
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}
