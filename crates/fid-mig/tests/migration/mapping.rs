use super::*;
use fid_gdt::chars::{
    dprof::{parse_profile, Branch, DprofState, KeyVocabulary, ProfileRef},
    model::ToleranceLimits,
    qpid::{CounterRng, IdSource, QpidAssigner},
    spec::StdRef,
};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_res::trans::model::Outcome;
use fid_mig::proj::{
    align,
    char::{ImportedCharacteristic, Mapper},
    maprep::{Locator, MapItem, Reason, Status},
};
use fid_xml::{read_slice, EventKind};
use std::collections::{BTreeMap, BTreeSet};
use xid::{ExternalId, Kind, XidIndex};

#[test]
fn exact_known_transforms_with_lock_and_rejections() -> Test {
    let p = builtin("qif-generic")?;
    let mut index = XidIndex::default();
    for (name, expected) in [("matrix", "expected-si"), ("axes", "expected-axes")] {
        let v = json(&format!("proj/align/{name}.json"))?;
        let (entity, item) = align::map(&p, &v, Locator::Row(1), SOURCE, None, &mut index)?;
        let mut a = entity.ok_or("alignment")?;
        assert!(a.imported_known_transform());
        assert_eq!(a.external_id().source_sha256(), SOURCE);
        assert_eq!(item.status, Status::Mapped);
        if name == "axes" {
            assert!(item.detail.ok_or("missing detail")?.as_display().to_string().contains("Gram-Schmidt"));
        } else {
            assert_eq!(a.label.as_display().to_string(), "incumbent:demo:ALN_MAIN");
        }
        let transform = a.transform().transform;
        let (r, t) = (transform.rotation(), transform.translation());
        let actual: [f64; 16] = [
            r[0][0], r[0][1], r[0][2], t[0], r[1][0], r[1][1], r[1][2], t[1], r[2][0], r[2][1], r[2][2], t[2], 0.0,
            0.0, 0.0, 1.0,
        ];
        let want = json(&format!("proj/align/{expected}.json"))?;
        assert_eq!(rows(&want)?.len(), 16);
        for (value, expected) in actual.iter().zip(rows(&want)?) {
            assert_eq!(value.to_bits(), num(expected)?.to_bits());
        }
        assert!(a.replace_explicit(fid_uuid::Uuid::NIL, [0.0; 16]).is_err());
        assert_eq!(a.transform().transform, transform);
    }
    let (none, item) = align::map(&p, &json("proj/align/skewed.json")?, Locator::Row(2), SOURCE, None, &mut index)?;
    assert!(none.is_none());
    assert_eq!((item.status, item.reason), (Status::Unsupported, Some(Reason::ValueOutOfRange)));
    assert!(index.lookup("demo", Kind::Alignment, "SKEW").is_empty());
    let mut v = fid_canon::parse(
        br#"{"id":"A","name":"A","rotation":[1,0,0,0,1,0,0,0,1],"translation":[1,2,3],"parent":"B","unit":"in"}"#,
    )?;
    let (entity, item) = align::map(&p, &v, Locator::Row(3), SOURCE, None, &mut index)?;
    let a = entity.ok_or("missing parent")?;
    assert_eq!(a.parent, None);
    assert_eq!(a.transform().transform.translation()[0], 0.0254);
    assert_eq!((item.status, item.reason), (Status::Partial, Some(Reason::MissingField)));
    if let CValue::Obj(ref mut o) = v {
        o.remove("unit");
    }
    let (none, item) = align::map(&p, &v, Locator::Row(4), SOURCE, None, &mut index)?;
    assert!(none.is_none());
    assert_eq!(item.reason, Some(Reason::UnitUnknown));
    Ok(())
}

const ASME: &str = "std:asme:y14.5:2018";
pub(super) fn profiles() -> Test<(DprofState, ProfileRef)> {
    let vocab = KeyVocabulary::new(["placeholder.synthetic"])?;
    let doc=parse_profile(br#"{"schema":"fid.defaults-profile/1","dialect":"asme","edition":"y14.5-2018","version":"1.0.0","keys":{"placeholder.synthetic":true}}"#,&vocab)?;
    let mut dp = DprofState::new();
    let published = dp.publish(doc, Principal::Human, "synthetic.json", false)?;
    Ok((dp, published.reference().clone()))
}

fn map_record(
    p: &profile::MappingProfile,
    standard: Option<&str>,
    v: &CValue,
    dp: &mut DprofState,
    reference: &ProfileRef,
) -> Test<(Option<ImportedCharacteristic>, MapItem)> {
    let mut index = XidIndex::default();
    for name in ["A", "B"] {
        index.insert(ExternalId::new("demo", Kind::Feature, name, SOURCE)?);
    }
    let defaults = BTreeMap::from([(ASME.to_string(), reference.clone())]);
    let mapper = Mapper {
        principal: Principal::Human,
        profile: p,
        source: SOURCE,
        caller_unit: None,
        file_standard: standard,
        defaults: &defaults,
    };
    let mut rng = CounterRng::new(1, 0);
    let existing = BTreeSet::new();
    let mut assign = QpidAssigner::new(xid::namespace(), &mut rng, &existing);
    let result = mapper.map(v, Locator::Row(1), &mut index, &mut assign, dp)?;
    assert_eq!(rng.counter(), 0);
    Ok(result)
}

#[test]
fn eight_qif_identities_and_governing_specs() -> Test {
    let (mut dp, reference) = profiles()?;
    let p = builtin("qif-generic")?;
    let data = fixture("proj/char/qif-asme/characteristics.qif")?;
    let mut standard = None;
    let mut count = 0;
    for ev in read_slice(&data, Budget::new(Principal::Agent, &LimitRequest::default())?)? {
        if let EventKind::Start(e) = ev.kind {
            let v = CValue::Obj(
                e.attrs.iter().map(|a| (a.name.local.clone(), CValue::Str(a.value.raw().to_owned()))).collect(),
            );
            if e.name.local == "Characteristics" {
                standard = Some(string(&v, "standard")?.to_owned());
            }
            if !e.name.local.ends_with("CharacteristicItem") {
                continue;
            }
            let (entity, item) = map_record(&p, standard.as_deref(), &v, &mut dp, &reference)?;
            assert_eq!((item.status, item.reason), (Status::Mapped, None));
            let c = entity.ok_or("characteristic")?;
            assert_eq!(c.identity.source(), IdSource::Imported);
            assert_eq!(c.identity.as_str(), string(&v, "qpid")?);
            assert_eq!(c.spec(Branch::Working).ok_or("dialect")?.standards(), [StdRef::parse(ASME)?]);
            assert_eq!(c.model.parts().item.as_ref().ok_or("item")?.features.len(), 1);
            assert_eq!(ExternalId::from_qif(&c.qif)?, Some(c.external_id));
            count += 1;
        }
    }
    assert_eq!(count, 8);
    Ok(())
}

#[test]
fn five_dmis_rows_remain_undecidable_until_human_sets_spec() -> Test {
    let p = builtin("dmis-output-generic")?;
    let (mut dp, reference) = profiles()?;
    let mut count = 0;
    for line in String::from_utf8(fixture("proj/char/dmis-out-nodialect/tolerances.dmo")?)?.lines() {
        let Some((id, fields)) = line.split_once("=TOL/") else {
            continue;
        };
        let mut values = fields.split(',');
        let v = CValue::Obj(
            [
                ("id", id),
                ("kind", values.next().ok_or("kind")?),
                ("lower", values.next().ok_or("lower")?),
                ("upper", values.next().ok_or("upper")?),
                ("unit", "mm"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), CValue::Str(v.into())))
            .collect(),
        );
        let (entity, item) = map_record(&p, None, &v, &mut dp, &reference)?;
        assert_eq!((item.status, item.reason), (Status::Partial, Some(Reason::DialectUnset)));
        let mut c = entity.ok_or("entity")?;
        let ToleranceLimits::Linear(l) = &c.model.parts().dimension.as_ref().ok_or("dimension")?.limits else {
            return Err("family".into());
        };
        assert_eq!(l.min.as_ref().ok_or("lower")?.quantity().text(), "1.100");
        assert_eq!(c.evaluate(&dp, |_| Outcome::Conforms), Outcome::NotDecidable);
        let standard = StdRef::parse(ASME)?;
        let proposal = c.set_spec(&mut dp, Principal::Agent, &standard, &reference)?;
        assert_eq!(proposal.branch(), Branch::Agent);
        assert!(c.spec(Branch::Working).is_none() && c.spec(Branch::Agent).is_some());
        assert_eq!(c.evaluate(&dp, |_| Outcome::Conforms), Outcome::NotDecidable);
        c.set_spec(&mut dp, Principal::Human, &standard, &reference)?;
        assert_eq!(c.evaluate(&dp, |_| Outcome::Conforms), Outcome::Conforms);
        count += 1;
    }
    assert_eq!(count, 5);
    Ok(())
}

#[test]
fn csv_datum_and_kind_refusals() -> Test {
    let p = builtin("csv-points-generic")?;
    let (mut dp, reference) = profiles()?;
    for case in ["missing-datum", "unknown-kind"] {
        let csv = String::from_utf8(fixture(&format!("proj/char/csv-{case}/tolerances.csv"))?)?;
        let mut lines = csv.lines();
        let v = CValue::Obj(
            lines
                .next()
                .ok_or("header")?
                .split(',')
                .zip(lines.next().ok_or("row")?.split(','))
                .map(|(k, v)| (k.to_owned(), CValue::Str(v.into())))
                .collect(),
        );
        let (entity, item) = map_record(&p, None, &v, &mut dp, &reference)?;
        if case == "unknown-kind" {
            assert!(entity.is_none());
            assert_eq!((item.status, item.reason), (Status::Unsupported, Some(Reason::UnsupportedConstruct)));
        } else {
            assert_eq!((item.status, item.reason), (Status::Partial, Some(Reason::DatumUnresolved)));
            let c = entity.ok_or("position")?;
            let fcf = c.model.parts().fcf.as_ref().ok_or("feature control frame")?;
            assert_eq!(fcf.parts().segments.first().ok_or("segment")?.datums.len(), 2);
        }
    }
    Ok(())
}
