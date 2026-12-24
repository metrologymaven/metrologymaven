//! Independent lossless projection, command and XML conformance cases.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_io_reg::{Budget, Principal};
use fid_qif::{
    json::{agent, cmd, digest, proj},
    xml::valid::{validate_qif_xml, Report},
};
use fid_qif_model::{
    schema, AccuracySourceEnumType, FromXmlEvents, PositiveDecimalType, QIFDocumentType, SchemaIr, ToXmlEvents,
};
use std::path::Path;
fn data(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif").join(name)).unwrap()
}
fn json(name: &str) -> CValue {
    parse(&data(name)).unwrap()
}
fn budget() -> Budget {
    Budget::new(Principal::Script, &Default::default()).unwrap()
}
fn validate(ir: &SchemaIr, xml: &[u8]) -> Report {
    let events = fid_xml::read_slice(xml, budget()).unwrap();
    validate_qif_xml(ir, &events, &mut budget()).unwrap()
}
fn mini() -> SchemaIr {
    SchemaIr::from_json(&data("gen/rust/mini.ir.json")).unwrap()
}
#[test]
fn generated_types() {
    let value = PositiveDecimalType::new("1.50").unwrap();
    assert_eq!(value.content().lexical().as_str(), "1.50");
    let ev = value.to_xml_events();
    assert_eq!(PositiveDecimalType::from_xml_events(ev.clone()).unwrap().to_xml_events(), ev);
    assert_eq!(PositiveDecimalType::new("-0.1").unwrap_err().facet, "minExclusive");
    assert_eq!(AccuracySourceEnumType::new("NotAMember").unwrap_err().code(), "facet_violation");
}
#[test]
fn corpus() {
    let ir = schema().unwrap();
    for name in ["minimal", "lexical", "choice_order"] {
        let xml = data(&format!("json/proj/{name}.qif"));
        let report = validate(ir, &xml);
        assert_eq!(report.total, 0, "{report:?}");
        let events = fid_xml::read_slice(&xml, budget()).unwrap();
        let q = QIFDocumentType::from_xml_events(events.clone()).unwrap();
        assert_eq!(q.to_xml_events(), events);
        let model = proj::from_xml(&xml).unwrap();
        assert_eq!(digest::qif_canonical_bytes(&model).unwrap(), data(&format!("json/proj/golden/{name}.json")));
        assert_eq!(proj::from_json(&proj::to_json(&model).unwrap()).unwrap(), model);
    }
    let ir = mini();
    let xml = br#"<Items xmlns="urn:mini"><Item id="3"/><Ref target="3"/><A>-1.50</A><B>x</B><A>2.0</A></Items>"#;
    let model = proj::from_xml_with(&ir, xml).unwrap();
    let v = proj::to_json_with(&ir, &model).unwrap();
    assert!(String::from_utf8(to_canonical_bytes(&v).unwrap())
        .unwrap()
        .contains(r#""$el":[{"A":"-1.50"},{"B":"x"},{"A":"2.0"}]"#));
    assert_eq!(proj::from_json_with(&ir, &v).unwrap(), model);
    assert!(validate(&ir, xml).listed.is_empty());
    assert!(validate(&ir, &String::from_utf8_lossy(xml).replace("-1.50", "1e5").into_bytes()).total > 0);
}
#[test]
fn xml_whitespace_survives_lossless_import_and_count_validation() {
    let xml = String::from_utf8(data("json/proj/lexical.qif"))
        .unwrap()
        .replace("<QPId>", "<QPId> ")
        .replace("</QPId>", " </QPId>")
        .replace("1.50", " 1.50 ")
        .replace("4294967297", " 4294967297 ");
    assert_eq!(validate(schema().unwrap(), xml.as_bytes()).total, 0);
    let model = proj::from_xml(xml.as_bytes()).unwrap();
    let (bytes, _) = cmd::export_json(&model, false).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("\" 1.50 \""));
    let imported = cmd::import_json(&bytes).unwrap();
    assert_eq!(imported.model, model);
    assert_eq!(imported.ids.document().unwrap().to_string(), "4fe4bc76-78c7-4bfa-a14f-09e3159df650");

    let xml = String::from_utf8(data("xml/valid/count_off.qif")).unwrap().replace("n=\"3\"", "n=\" 3 \"");
    let report = validate(schema().unwrap(), xml.as_bytes());
    assert_eq!(report.total, 1);
    assert_eq!(report.listed[0].rule, "qif:count");
}

#[test]
fn date_time_facets_check_calendar_and_lexical_space_on_both_paths() {
    for (value, valid) in [
        (" 2000-02-29T23:59:59.123Z ", true),
        ("2024-02-29T24:00:00.000-14:00", true),
        ("-0001-01-01T00:00:00", true),
        ("12345-12-31T01:02:03+05:30", true),
        ("not a timestamp", false),
        ("1900-02-29T00:00:00", false),
        ("0000-01-01T00:00:00", false),
        ("2020-04-31T00:00:00Z", false),
        ("2020-12-00T00:00:00Z", false),
        ("2024-02-29 01:02:03", false),
        ("2024-02-29T24:00:00.1", false),
        ("2024-02-29T10:00:60Z", false),
        ("2024-02-29T10:00:00+14:01", false),
    ] {
        let xml = format!(r#"<AttributeTime xmlns="http://qifstandards.org/xsd/qif3" name="start" value="{value}"/>"#);
        let report = validate(schema().unwrap(), xml.as_bytes());
        assert_eq!(report.total == 0, valid, "{value} {report:?}");
        if !valid {
            assert_eq!(report.listed[0].rule, "xsd:facet");
        }
        let json =
            format!(r#"{{"$form":"qif-json/lossless@1","AttributeTime":{{"@name":"start","@value":"{value}"}}}}"#);
        assert_eq!(cmd::import_json(json.as_bytes()).is_ok(), valid, "{value}");
    }
}

#[test]
fn required_ordered_array_cannot_be_missing_or_empty() {
    let mut doc = json("json/cmd/ok.json");
    for empty in [false, true] {
        let CValue::Obj(root) = &mut doc else { panic!() };
        let Some(CValue::Obj(qif)) = root.get_mut("QIFDocument") else { panic!() };
        let Some(CValue::Obj(attrs)) = qif.get_mut("Attributes") else { panic!() };
        if empty {
            attrs.insert("$el".into(), CValue::Arr(vec![]));
        } else {
            attrs.remove("$el");
        }
        let err = proj::from_json(&doc).unwrap_err();
        assert_eq!(err.pointers, ["/QIFDocument/Attributes/$el"]);
        assert_eq!(cmd::import_json(&to_canonical_bytes(&doc).unwrap()).err().unwrap(), err);
    }
}

#[test]
fn ordered_choice_counts_each_selected_member_once() {
    use fid_qif_ir::{IrMaxOccurs, IrParticle};
    let mut ir = mini();
    let items = ir.types.get_mut("{urn:mini}ItemsType").unwrap();
    let Some(IrParticle::Choice { occurs, .. }) = items.particles.last_mut() else { panic!() };
    occurs.min = 2;
    occurs.max = IrMaxOccurs::Bounded(3);
    let xml = br#"<Items xmlns="urn:mini"><Item id="3"/><Ref target="3"/><A>1.2</A><B>x</B></Items>"#;
    let model = proj::from_xml_with(&ir, xml).unwrap();
    let mut value = proj::to_json_with(&ir, &model).unwrap();
    assert_eq!(proj::from_json_with(&ir, &value).unwrap(), model);
    for count in [1, 3, 4] {
        let CValue::Obj(root) = &mut value else { panic!() };
        let Some(CValue::Obj(items)) = root.get_mut("Items") else { panic!() };
        let Some(CValue::Arr(children)) = items.get_mut("$el") else { panic!() };
        children.resize(count, children[0].clone());
        assert_eq!(proj::from_json_with(&ir, &value).is_ok(), count == 3);
    }
}

#[test]
fn extension_and_blob() {
    let xml=br#"<Attributes xmlns="http://qifstandards.org/xsd/qif3" n="1"><AttributeUser name="Demo" nameUserAttribute="custom"><UserDataXML><k:custom xmlns:k="urn:example">content</k:custom></UserDataXML></AttributeUser></Attributes>"#;
    let model = proj::from_xml(xml).unwrap();
    let value = proj::to_json(&model).unwrap();
    assert_eq!(proj::from_json(&value).unwrap(), model);
    let encoded = String::from_utf8(to_canonical_bytes(&value).unwrap()).unwrap();
    assert!(encoded.contains("$ext") && encoded.contains("urn:example"));
    let blob=parse(br#"{"$form":"qif-json/lossless@1","MeasuredPointSet":{"@id":1,"@count":3,"$blob":{"sha256":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","bytes":"72","media_type":"application/octet-stream"}}}"#).unwrap();
    let model = proj::from_json(&blob).unwrap();
    assert_eq!(proj::to_json(&model).unwrap(), blob);
    assert!(model.root.children.is_empty());
    let bad = parse(br#"{"$form":"qif-json/lossless@1","Characteristics":{"@colour":"green"}}"#).unwrap();
    let err = proj::from_json(&bad).unwrap_err();
    assert_eq!(err.code, "qif_json_invalid");
    assert!(err.pointers[0].ends_with("/@colour"), "{err:?}");
    assert_eq!(
        proj::check_version(&proj::RULES.replace("attr_prefix", "unknown_key")).unwrap_err().code,
        "projection_version_not_bumped"
    );
}
#[test]
fn untrusted_agent() {
    let model = proj::from_xml(&data("json/agent/model.qif")).unwrap();
    let form = agent::agent_view(&model).unwrap();
    let stripped = agent::prepare_import(form.clone()).unwrap();
    assert_eq!(stripped.1, 37);
    assert_eq!(to_canonical_bytes(&stripped.0).unwrap(), digest::qif_canonical_bytes(&model).unwrap());
    assert_eq!(agent::prepare_import(json("json/agent/agent_edited.json")).unwrap(), stripped);
    assert_eq!(agent::prepare_import(json("json/agent/summary.json")).unwrap_err().code, "qif_json_lossy_form");
    assert_eq!(agent::prepare_import(parse(b"{}").unwrap()).unwrap_err().code, "qif_json_invalid");
    assert_eq!(cmd::import_json(&to_canonical_bytes(&form).unwrap()).unwrap().derived_removed, 37)
}
#[test]
fn conformance() {
    let CValue::Arr(vectors) = json("json/digest/vectors.json") else { panic!("vectors") };
    assert!(vectors.len() >= 20);
    for value in vectors {
        let CValue::Obj(test) = value else { panic!("vector") };
        let m = proj::from_json(&test["doc"]).unwrap();
        assert_eq!(CValue::Str(digest::qif_digest(&m).unwrap().as_str().into()), test["digest"]);
        assert_eq!(CValue::Str(String::from_utf8(digest::qif_canonical_bytes(&m).unwrap()).unwrap()), test["canonical"])
    }
    let a = String::from_utf8(data("json/digest/doc.qif")).unwrap();
    let b = a.replace("1.50", "1.5");
    let m = proj::from_xml(a.as_bytes()).unwrap();
    let d = digest::qif_digest(&m).unwrap();
    assert_ne!(digest::qif_digest(&proj::from_xml(b.as_bytes()).unwrap()).unwrap(), d);
    let imported = cmd::import_json(&data("json/cmd/ok.json")).unwrap();
    assert_eq!(imported.digest, d);
    let (bytes, canonical) = cmd::export_json(&imported.model, false).unwrap();
    assert_eq!(cmd::import_json(&bytes).unwrap().digest, canonical);
    assert_eq!(canonical, d);
    let bad = cmd::import_json(&data("json/cmd/bad_schema.json")).err().unwrap();
    assert_eq!(bad.code, "qif_json_invalid");
    assert_eq!(bad.pointers, vec!["/QIFDocument/Attributes/$el/0/AttributeD1/@value"]);
    assert_eq!(cmd::import_json(&data("json/cmd/summary.json")).err().unwrap().code, "qif_json_lossy_form");
    assert_eq!(cmd::command_defs().unwrap().len(), 2);
    assert!(cmd::import_command().is_ok() && cmd::export_command().is_ok())
}
#[test]
fn invalid_xml() {
    let ir = schema().unwrap();
    let missing = validate(ir, &data("xml/valid/missing_child.qif"));
    assert_eq!(missing.total, 1);
    assert_eq!(missing.listed[0].rule, "xsd:content");
    assert_eq!(missing.listed[0].at.line, Some(1));
    let count = validate(ir, &data("xml/valid/count_off.qif"));
    assert_eq!(count.total, 1);
    assert_eq!(count.listed[0].rule, "qif:count");
    assert!(count.listed[0].detail.contains('3') && count.listed[0].detail.contains('4'));
    let many = validate(ir, &data("xml/valid/many_errors.qif"));
    assert_eq!(many.total, 250);
    assert_eq!(many.listed.len(), 100);
    assert!(many.listed.windows(2).all(|w| w[0].at.byte < w[1].at.byte));
    let mini = mini();
    let badref = validate(&mini, &data("xml/valid/dangling_keyref.qif"));
    assert_eq!(badref.total, 1, "{badref:?}");
    assert_eq!(badref.listed[0].detail, "Link");
    let valid = String::from_utf8(data("xml/valid/xsitype.qif")).unwrap();
    assert_eq!(validate(&mini, valid.as_bytes()).total, 0);
    let leading_zero = valid.replace("id=\"1\"", "id=\"01\"");
    assert_eq!(validate(&mini, leading_zero.as_bytes()).total, 0);
    let duplicate = leading_zero.replace("<Ref", "<Item id=\"1\"/><Ref");
    assert!(validate(&mini, duplicate.as_bytes()).listed.iter().any(|v| v.rule == "xsd:key"));
    assert!(validate(&mini, valid.replace("SpecialType", "RefType").as_bytes())
        .listed
        .iter()
        .any(|v| v.rule == "xsd:type"));
}

use fid_io_reg::{
    env::{
        export::{ExportEnv, ExportParams, ExportRun, SourceRef},
        import::{register_import_events, ImportEnv, ImportParams, ImportRun},
    },
    prov::{PrincipalCommit, PrincipalKind},
    Registry, RootAccess, RootId, RootSet,
};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree};
use fid_replay::ReplayOutcome;

#[test]
fn command_roundtrip() {
    let project = Uuid::parse("018ee362-73fa-7000-8000-000000000001").unwrap();
    let mut registry = Registry::new();
    use fid_project::Uuid;
    cmd::register(&mut registry).unwrap();
    let reader = cmd::import_command().unwrap();
    let writer = cmd::export_command().unwrap();
    let expected = data("json/cmd/ok.json");
    let model = cmd::import_json(&expected).unwrap().model;
    let dir = std::env::temp_dir().join(format!(
        "fid-interop-qif-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let mut roots = RootSet::new();
    roots.insert(
        RootId::new("in").unwrap(),
        RootAccess::Import,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif/json/cmd"),
    );
    roots.insert(RootId::new("out").unwrap(), RootAccess::Export, &dir);
    let mut types = ElementTypeRegistry::new();
    for kind in ["qif.document", "qif.entity"] {
        types
            .register(ElementTypeDef::new(kind, fid_canon::parse(br#"{"type":"object"}"#).unwrap(), "result").unwrap())
            .unwrap();
    }
    register_import_events(&mut types, &[reader.id()]).unwrap();
    let before = Tree::new(project, std::sync::Arc::new(types)).unwrap();
    let commitment =
        PrincipalCommit { kind: PrincipalKind::Agent, commit: fid_canon::Digest([1; 32]), on_behalf_of_commit: None };
    let env = ImportEnv::new(&registry, &roots, fid_io_reg::Principal::Agent, commitment, &before, project);
    let summary = ImportParams::new("root://in/summary.json");
    assert_eq!(reader.prepare(&env, &summary, None).unwrap_err().code(), "qif_json_lossy_form");
    let bad = ImportParams::new("root://in/bad_schema.json");
    let err = reader.prepare(&env, &bad, None).unwrap_err();
    assert_eq!(err.code(), "qif_json_invalid");
    assert!(err.to_string().contains("/QIFDocument/Attributes/$el/0/AttributeD1/@value"), "{err}");
    let params = ImportParams::new("root://in/ok.json");
    let plan = reader.prepare(&env, &params, None).unwrap();
    let event = plan.event().clone();
    let recorded = String::from_utf8(event.to_json().unwrap()).unwrap();
    assert!(recorded.contains("qif_digest"));
    assert_eq!(reader.replay(&env, &event, plan.events()).unwrap(), ReplayOutcome::Identical);
    let mut after = before.clone();
    let committed = plan.commit(&mut after).unwrap();
    assert_eq!(committed.report.entity_counts().values().sum::<u64>(), 1);
    let report_bytes = committed.report.canonical_bytes().unwrap();
    assert_eq!(fid_io_reg::ImportReport::from_json(&report_bytes).unwrap(), committed.report);
    let text = String::from_utf8(report_bytes).unwrap();
    assert!(text.contains("derived_removed") && text.contains("qif_digest"));
    let raw = ImportParams::new("C:/untrusted.json");
    assert_eq!(reader.prepare(&env, &raw, None).unwrap_err().code(), "raw_path_forbidden");
    let target = "root://out/copy.json";
    let src = SourceRef::One(project.to_string());
    let export = ExportEnv::new(&registry, &roots, fid_io_reg::Principal::Agent);
    let params = ExportParams::new(src, None, target);
    let report = writer.run(&export, &params, &model).unwrap();
    assert_eq!(std::fs::read(dir.join("copy.json")).unwrap(), expected);
    assert!(writer.run(&export, &params, &model).is_err());
    std::fs::remove_file(dir.join("copy.json")).unwrap();
    assert_eq!(writer.replay(&export, &report.event, &model).unwrap(), ReplayOutcome::Identical);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn linear_tolerance_shared_choice_element_roundtrips_without_duplication() {
    let ir = schema().unwrap();
    let xml = br#"<QIFDocument xmlns="http://qifstandards.org/xsd/qif3" versionQIF="3.0.0" idMax="4"><QPId>4fe4bc76-78c7-4bfa-a14f-09e3159df650</QPId><StandardsDefinitions n="1"><Standard id="1"><Organization><StandardsOrganizationEnum>ISO</StandardsOrganizationEnum></Organization><Designator>1101</Designator></Standard></StandardsDefinitions><FileUnits><PrimaryUnits><LinearUnit><UnitName>mm</UnitName></LinearUnit></PrimaryUnits></FileUnits><Characteristics><FormalStandardId>1</FormalStandardId><CharacteristicDefinitions n="1"><DiameterCharacteristicDefinition id="2"><Tolerance><MaxValue linearUnit="mm">0.15</MaxValue><MinValue linearUnit="mm">-0.1</MinValue><DefinedAsLimit>false</DefinedAsLimit></Tolerance></DiameterCharacteristicDefinition></CharacteristicDefinitions><CharacteristicNominals n="1"><DiameterCharacteristicNominal id="3"><CharacteristicDefinitionId>2</CharacteristicDefinitionId><TargetValue linearUnit="mm">12.5</TargetValue></DiameterCharacteristicNominal></CharacteristicNominals><CharacteristicItems n="1"><DiameterCharacteristicItem id="4"><CharacteristicNominalId>3</CharacteristicNominalId></DiameterCharacteristicItem></CharacteristicItems></Characteristics></QIFDocument>"#;
    let report = validate(ir, xml);
    assert_eq!(report.total, 0, "{report:?}");
    let model = proj::from_xml_with(ir, xml).unwrap();
    let json = proj::to_json_with(ir, &model).unwrap();
    let round_tripped = proj::from_json_with(ir, &json).unwrap();
    assert_eq!(round_tripped, model);
}
