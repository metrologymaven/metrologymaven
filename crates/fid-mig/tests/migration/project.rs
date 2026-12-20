use super::*;
use fid_gdt::chars::qpid::{QifIdentityView, QifStrAttribute};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_mig::{cover::taxo, proj::maprep::*};
use fid_uuid::Uuid;
use fid_xml::{read_slice, EventKind};
use xid::{ExternalId, Kind, XidIndex};

#[test]
fn profiles_are_admitted_bounded_and_closed() -> Test {
    let reg = register()?;
    let p = profile::load(&fixture("proj/profile/csv-points-generic.json")?, &reg)?;
    assert_eq!(p, builtin("csv-points-generic")?);
    assert_eq!(p.digest.as_str().as_bytes(), fixture("proj/profile/csv-points-generic.digest")?);
    assert_eq!(p.version.to_string(), "1.0.0");
    assert_eq!(profile::load(&fixture("proj/profile/pending.json")?, &reg), Err(profile::NOT_ADMITTED));
    assert_eq!(profile::load(&fixture("proj/profile/no-unit-rule.json")?, &reg), Err(profile::INVALID));
    assert_eq!(profile::load(&vec![b' '; profile::MAX_BYTES + 1], &reg), Err(profile::INVALID));
    for (name, _) in profile::BUILTINS {
        let p = builtin(name)?;
        let bytes = fixture(&format!("cover/taxo/ok/{}.json", p.format_id))?;
        let (tax, errors) = taxo::parse_taxonomy(name, &bytes);
        assert!(errors.is_empty(), "{errors:?}");
        let tax = tax.ok_or("taxonomy")?;
        profile::check(&p, &tax)?;
        if name == "csv-points-generic" {
            let bad = profile::load(&fixture("proj/profile/bad-construct.json")?, &reg)?;
            assert!(profile::check(&bad, &tax)
                .is_err_and(|e| e.contains("PROFILE-CONSTRUCT") && e.contains("point_set.weighted")));
        }
    }
    let bytes = String::from_utf8(fixture("proj/profile/csv-points-generic.json")?)?;
    assert_eq!(profile::load(bytes.replace("src.csv", "src.qif").as_bytes(), &reg), Err(profile::NOT_ADMITTED));
    assert_eq!(
        profile::load(bytes.replace("\"frame\": \"from_file\"", "\"other\": \"from_file\"").as_bytes(), &reg),
        Err(profile::INVALID)
    );
    Ok(())
}

#[test]
fn independent_uuid_vectors_and_nfc_index() -> Test {
    let fixture = json("proj/xid/ids.json")?;
    let ids = rows(&fixture)?;
    assert_eq!(ids.len(), 20);
    let kinds = [Kind::Feature, Kind::PointSet, Kind::Alignment, Kind::Characteristic, Kind::Datum];
    for v in ids {
        let x = get(v, "external")?;
        let kind = string(x, "kind")?;
        let kind = kinds.iter().find(|k| k.as_str() == kind).ok_or("kind")?;
        let id = ExternalId::new(
            string(x, "namespace")?,
            *kind,
            string(x, "incumbent_id")?,
            Digest::parse(string(x, "source_sha256")?)?,
        )?;
        assert_eq!(id.entity_id().to_string(), string(v, "entity")?);
    }
    let mut index = XidIndex::default();
    let a = ExternalId::new("demo", Kind::Datum, "A\u{030a}", SOURCE)?;
    let b = ExternalId::new("demo", Kind::Datum, "Å", Digest::from_bytes([2; 32]))?;
    let second = index.insert(b);
    let first = index.insert(a.clone());
    assert_eq!(index.insert(a.clone()), first);
    assert_eq!(index.lookup("demo", Kind::Datum, "Å"), [first, second]);
    assert!(index.lookup("demo", Kind::Feature, "Å").is_empty());
    assert_eq!(index.reverse(first), Some(&a));
    for bad in ["", &"é".repeat(129)] {
        assert_eq!(ExternalId::new("demo", Kind::Datum, bad, SOURCE), Err(xid::INVALID));
    }
    Ok(())
}

#[test]
fn qif_passthrough_and_duplicate_refusal() -> Test {
    let src = fixture("proj/xid/roundtrip.qif")?;
    let mut view = QifIdentityView::default();
    for event in read_slice(&src, Budget::new(Principal::Agent, &LimitRequest::default())?)? {
        if let EventKind::Start(e) = event.kind {
            if e.name.local == "AttributeStr" {
                let attr = |key: &str| {
                    e.attrs.iter().find(|a| a.name.local == key).map(|a| a.value.raw().to_owned()).ok_or("attribute")
                };
                view.attributes.push(QifStrAttribute { name: attr("name")?, value: attr("val")? });
            }
        }
    }
    let original = ExternalId::new("demo", Kind::Characteristic, "QA-3", Digest::from_bytes([4; 32]))?;
    let mut exported = QifIdentityView::default();
    original.attach(&mut exported)?;
    original.attach(&mut exported)?;
    assert_eq!(exported, view);
    assert_eq!(ExternalId::from_qif(&view)?, Some(original));
    view.attributes.extend(exported.attributes);
    assert_eq!(ExternalId::from_qif(&view), Err(xid::INVALID));
    Ok(())
}

fn report(items: &[CValue]) -> Test<MappingReport> {
    let mut b = Builder::new(Header::new(&builtin("csv-points-generic")?, SOURCE, "1.0.0"));
    for v in items {
        let mut item = MapItem::unmapped(Locator::Row(num(get(v, "locator")?)? as u32), string(v, "construct_id")?);
        item.status = match string(v, "status")? {
            "MAPPED" => Status::Mapped,
            "PARTIAL" => Status::Partial,
            "UNSUPPORTED" => Status::Unsupported,
            _ => return Err("status".into()),
        };
        item.reason = match string(v, "reason").ok() {
            Some("missing_field") => Some(Reason::MissingField),
            Some("unsupported_construct") => Some(Reason::UnsupportedConstruct),
            _ => None,
        };
        item.entity = string(v, "entity").ok().map(Uuid::parse).transpose()?;
        b.push(item);
    }
    Ok(b.finish()?)
}

#[test]
fn report_matches_bytes_and_reversed_input() -> Test {
    let items = json("proj/maprep/items.json")?;
    let mut items = rows(&items)?.to_vec();
    let result = report(&items)?;
    assert_eq!(result.counts, Counts { mapped: 22, partial: 5, unsupported: 3 });
    assert_eq!(result.canonical, fixture("proj/maprep/expected.json")?);
    items.reverse();
    assert_eq!(result.digest, report(&items)?.digest);
    for (status, reason) in
        [(Status::Mapped, Some(Reason::MissingField)), (Status::Partial, None), (Status::Unsupported, None)]
    {
        let mut builder = Builder::new(result.header.clone());
        let mut item = MapItem::unmapped(Locator::Row(1), "result.row");
        item.status = status;
        item.reason = reason;
        builder.push(item);
        assert_eq!(builder.finish().err(), Some("maprep_invalid"));
    }
    Ok(())
}
