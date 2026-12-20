//! Synthetic identity, cross-reference and extension cases. No external files.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_project::{Bits, IdService, Observation, ReplaySource, Uuid, V7_RANDOM_BITS};
use fid_qif::{
    compare,
    ids::{
        ext::{FxValue, Schema, ValueKind},
        xref::{Link, ProjectIndex},
        Bindings, Error,
    },
    Equality,
};
use std::{collections::BTreeSet, fs, path::Path};

fn input(path: &str) -> Vec<u8> {
    fs::read(Path::new("../../fixtures/io/qif/ids").join(format!("{path}.qif"))).unwrap()
}
fn schema() -> Schema {
    let mut rules = Schema::default();
    rules.register("urn:example:fx", "ResultProvenance", 1, ValueKind::Text).unwrap();
    rules
}
fn bind(path: &str) -> Bindings {
    Bindings::read(&input(path), &schema()).unwrap()
}
fn observations() -> ReplaySource {
    ReplaySource::new(
        (1..=2)
            .flat_map(|n| [Observation::NowMs(n), Observation::RandomBits(Bits::new(V7_RANDOM_BITS, 1).unwrap())])
            .collect(),
    )
}
#[test]
fn imported_and_created_ids_persist_after_deletion() {
    let mut ids = bind("map/ids_basic").ids;
    let original = ids.entries().map(|(id, e)| (id, e.qpid)).collect::<Vec<_>>();
    assert_eq!(original.iter().filter(|(_, v)| v.is_some()).count(), 3);
    assert_eq!(original.iter().map(|p| p.0).collect::<Vec<_>>(), (1..=12).collect::<Vec<_>>());
    for (id, q) in &original {
        let entity = ids.resolve(*id).unwrap();
        if let Some(u) = q {
            assert_eq!(*u, entity)
        } else {
            assert_eq!(entity.version(), 5)
        }
    }
    let mut replay = observations();
    let known = BTreeSet::new();
    let mut service = IdService::new(ids.document().unwrap(), &mut replay, &known);
    let a = ids.create(&mut service).unwrap();
    let b = ids.create(&mut service).unwrap();
    assert_eq!(a.version(), 7);
    ids.allocate().unwrap();
    ids.allocate().unwrap();
    assert_eq!((ids.integer(&a), ids.integer(&b)), (Some(13), Some(14)));
    assert!(ids.remove(ids.resolve(4).unwrap()));
    let derived = ids.derive(&service, &fid_canon::CValue::Str("new feature".into())).unwrap();
    ids.allocate().unwrap();
    assert_eq!(ids.integer(&derived), Some(15));
    assert_eq!(derived.version(), 5);
    assert_eq!(ids.resolve(4), None);
    for (i, q) in original.into_iter().filter(|(i, _)| *i != 4) {
        assert_eq!(ids.entries().find(|(id, _)| *id == i).unwrap().1.qpid, q)
    }
}
#[test]
fn fallback_duplicate_and_exhaustion_are_deterministic() {
    let a = bind("map/no_qpid").ids;
    let b = bind("map/no_qpid").ids;
    assert_eq!(a.resolve(1), b.resolve(1));
    assert_ne!(a.resolve(1), a.resolve(2));
    let first = Bindings::read(&input("map/dup_id"), &schema()).err().unwrap();
    assert_eq!(first.code(), "qif_duplicate_id");
    assert!(matches!(first,Error::Duplicate{first,second,..} if first.line==Some(2)&&second.line==Some(3)));
    let mut ids = bind("map/ids_basic").ids;
    let pos = fid_io_reg::Position::byte(99);
    assert_eq!(ids.import(99, ids.resolve(1), pos).unwrap_err().code(), "qif_duplicate_id");
    ids.import(u32::MAX, None, pos).unwrap();
    let created = ids.create(&mut IdService::new(Uuid::NIL, &mut observations(), &Vec::new())).unwrap();
    assert_eq!(ids.allocate().unwrap_err().code(), "qif_id_exhausted");
    assert_eq!(ids.integer(&created), None)
}
#[test]
fn links_follow_either_import_order_without_mutating_the_wire_reference() {
    let results = bind("xref/results");
    let mbd = bind("xref/mbd");
    let mut documents = ProjectIndex::default();
    let references = results.references.clone();
    documents.insert(results.ids).unwrap();
    assert_eq!(references.len(), 2);
    for &r in &references {
        assert_eq!(documents.resolve(r), Link::DocumentAbsent)
    }
    let mut reverse = ProjectIndex::default();
    reverse.insert(mbd.ids.clone()).unwrap();
    reverse.insert(bind("xref/results").ids).unwrap();
    documents.insert(mbd.ids.clone()).unwrap();
    for &r in &references {
        assert_eq!(documents.resolve(r), Link::Resolved(mbd.ids.resolve(r.xid).unwrap()));
        assert_eq!(documents.resolve(r), reverse.resolve(r));
    }
    assert_eq!(results.references, references);
    let bad = bind("xref/results_bad").references[0];
    assert_eq!(documents.resolve(bad), Link::Unresolved(bad));
    assert_eq!(documents.resolve(bad).warning(), Some("xref_unresolved"));
}
#[test]
fn vendor_and_versioned_content_round_trip_under_qif_norm() {
    for name in ["ext/userdata", "ext/fx_v1", "ext/fx_v99", "ext/qpid_ref"] {
        let doc = bind(name);
        let bag = &doc.bags[0];
        assert!(bag.namespaces.iter().any(|ns| ns.prefix.as_deref() == Some("v")));
        let xml = String::from_utf8(input(name)).unwrap();
        let (bytes, warnings) = bag.export(&BTreeSet::new()).unwrap();
        assert!(warnings.is_empty());
        let hook = if name == "ext/qpid_ref" { "Attributes" } else { "UserDataXML" };
        let end = format!("</{hook}>");
        let mut out = xml.clone();
        out.replace_range(
            xml.find(&format!("<{hook}>")).unwrap()..xml.find(&end).unwrap() + end.len(),
            &String::from_utf8(bytes.unwrap()).unwrap(),
        );
        assert_eq!(compare(xml.as_bytes(), out.as_bytes()).unwrap(), Equality::Equal);
        if name == "ext/fx_v1" {
            assert_eq!(bag.typed()[0].value(), &FxValue::Text("journal & lot".into()))
        }
        if name == "ext/fx_v99" {
            assert_eq!(bag.import_warnings()[0].code(), "fx_version_unknown");
            assert!(bag.typed().is_empty())
        }
        let (removed, dropped) = bag.export(&BTreeSet::from([bag.host])).unwrap();
        assert!(removed.is_none());
        assert_eq!(dropped[0].code(), "extension_dropped_with_host");
        if name == "ext/qpid_ref" {
            let (kept, dangling) = bag.export(&BTreeSet::from([doc.ids.resolve(8).unwrap()])).unwrap();
            assert!(kept.is_some());
            assert_eq!(dangling[0].code(), "dangling_extension_ref")
        }
    }
}
#[test]
fn refuse_oversized_extension() {
    let xml = format!(
        "<QIFDocument><F id=\"1\"><UserDataXML>{}</UserDataXML></F></QIFDocument>",
        "a".repeat(17 * 1024 * 1024)
    );
    assert_eq!(Bindings::read(xml.as_bytes(), &schema()).err().unwrap().code(), "limit_exceeded");
}

#[test]
fn only_one_schema_qualified_identity_is_allowed() {
    let value = "00000000-1111-4222-8333-000000000010";
    let read = |fields: &str, children: &str| {
        let xml = format!(
            r#"<QIFDocument xmlns="urn:example:qif" xmlns:v="urn:example:vendor"><Feature id="1" {fields}>{children}</Feature></QIFDocument>"#
        );
        Bindings::read(xml.as_bytes(), &schema())
    };
    let vendor = read("", &format!("<v:QPId>{value}</v:QPId>")).unwrap();
    assert_eq!(vendor.ids.entries().next().unwrap().1.qpid, None);
    let attr = format!(r#"QPId="{value}""#);
    let child = format!("<QPId>{value}</QPId>");
    assert_eq!(read("", &child).unwrap().ids.resolve(1), Some(Uuid::parse(value).unwrap()));
    for result in [read(&attr, &child), read(&format!(r#"{attr} qpid="{value}""#), ""), read("", &child.repeat(2))] {
        assert!(matches!(result, Err(Error::Invalid("duplicate QPId field"))));
    }
}
