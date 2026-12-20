use super::*;
use fid_gdt::chars::record::Quantity;
use fid_geo_frame::{AuthoredQuantity, Unit};
use fid_mig::{
    parallel::{diff::*, pair::*},
    study::stats::*,
};
use fid_types::PrincipalKind;
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use xid::{ExternalId, Kind, XidIndex};

#[test]
fn immutable_transcription_and_gdt_record_digests() -> Test {
    use fid_gdt::{
        chars::{
            dprof::CharId,
            interp::RegisterView,
            qpid::CounterRng,
            record::{
                AlgorithmRef, EvaluationBasis, InputDigests, KernelVersion, Measurand, ResultRecordBuilder, RunId,
                Uncertainty,
            },
            spec::{GoverningSpec, InheritedFrom, Standards, StdRef},
        },
        dmt_flow::status::JournalExtract,
    };
    use fid_io_res::trans::model::{transcribe, SourceInfo, SourceRow};
    let data = json("parallel/pair/xid/rows.json")?;
    let mut source_rows = Vec::new();
    let mut records = Vec::new();
    let mut index = XidIndex::default();
    let (profiles, profile_ref) = mapping::profiles()?;
    let profile = profiles.profiles().next().ok_or("profile")?.doc();
    let standard = StdRef::parse("std:asme:y14.5:2018")?;
    let spec =
        GoverningSpec::new(standard.body(), Standards::new(vec![standard])?, profile_ref, InheritedFrom::Explicit)?;
    let journal = JournalExtract::load(include_bytes!("../../../../fixtures/gdt/interp/flatness_signed/journal.json"))?;
    let register = RegisterView::none(&journal);
    let uncertainty = fid_kunc::UncertaintyStatement::parse_canonical(include_bytes!(
        "../../../../fixtures/unc/stmt/valid/uec2_lpu.json"
    ))?;
    for row in rows(&data)? {
        let id = string(row, "incumbent_id")?;
        let char_id = string(row, "char_id")?;
        let entity = index.insert(ExternalId::new("demo", Kind::Characteristic, string(row, "external")?, SOURCE)?);
        source_rows.push(SourceRow {
            characteristic: Some(id.into()),
            value: Some("0.10".into()),
            unit: Some("mm".into()),
            ..Default::default()
        });
        let record = ResultRecordBuilder::new(RunId::parse("run-migration")?, CharId::parse(char_id).ok_or("char ID")?)
            .measurand(Measurand::parse(string(row, "name")?)?)
            .evaluation_basis(EvaluationBasis::DirectReading)
            .value(Quantity::new(0.0001, "si:m")?)
            .uncertainty(Uncertainty::of(&uncertainty))
            .bind_decision(None, None)
            .spec(spec.clone())
            .algorithm(AlgorithmRef::parse("core.unit.normalise@1.0.0")?)
            .kernel_version(KernelVersion::parse("1.0.0")?)
            .input_digests(InputDigests::new(vec![SOURCE])?)
            .journal_entry(Digest::from_bytes([2; 32]))
            .interpretation(&[], Some(profile), &register)
            .finish()?;
        records.push((entity, record));
    }
    let mut rng = CounterRng::new(1, 0);
    let existing = std::collections::BTreeSet::new();
    let ids = fid_project::IdService::new(xid::namespace(), &mut rng, &existing);
    let source = SourceInfo {
        software: "Synthetic".into(),
        version: None,
        file_sha256: SOURCE,
        imported_at: "2026-11-17T00:00:00Z".into(),
        format: "csv".into(),
    };
    let transcription = transcribe(&source_rows, &source, &ids)?;
    let before = transcription.to_canonical_json()?;
    let digests = || records.iter().map(|(_, r)| r.digest()).collect::<Vec<_>>();
    let before_local = digests();
    let left = transcription
        .results()
        .iter()
        .map(|r| IncumbentRow::from_record(r, ""))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.code())?;
    let right = records
        .iter()
        .map(|(entity, r)| OurRow::from_record(r, *entity, ""))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.code())?;
    let links = pair("demo", &index, &left, &right, None, &BTreeMap::new()).map_err(|e| e.code())?;
    assert_eq!(links.pairs.len(), 10);
    assert_eq!(before, transcription.to_canonical_json()?);
    assert_eq!(before_local, digests());
    let inputs = PairInputs::from_records(
        transcription.results().first().ok_or("record")?,
        &records.first().ok_or("record")?.1,
        Some(ZoneWidth::Geometric(0.1)),
    )
    .map_err(|e| e.code())?;
    assert_eq!(diff(inputs, DEFAULT_THRESHOLD).map_err(|e| e.code())?.signed, Some(0.0));
    Ok(())
}

fn decision(v: &CValue) -> Test<Outcome> {
    match num(v)? as u8 {
        0 => Ok(Outcome::Conforms),
        1 => Ok(Outcome::Nonconforms),
        2 => Ok(Outcome::Indeterminate),
        3 => Ok(Outcome::NotDecidable),
        _ => Err("decision".into()),
    }
}

#[test]
fn pair_by_external_id_and_only_by_confirmed_table() -> Test {
    let raw = json("parallel/pair/xid/rows.json")?;
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut index = XidIndex::default();
    for r in rows(&raw)? {
        let id = string(r, "incumbent_id")?;
        let name = string(r, "name")?;
        left.push(IncumbentRow { incumbent_id: id.to_owned(), name: name.to_owned() });
        let entity_id = index.insert(ExternalId::new("demo", Kind::Characteristic, string(r, "external")?, SOURCE)?);
        let char_id = Uuid::parse(string(r, "char_id")?)?;
        assert_eq!(entity_id, char_id);
        right.push(OurRow { char_id, entity_id, name: name.to_uppercase() });
    }
    right.reverse();
    let original = (left.clone(), right.clone());
    let who = BTreeMap::from([("qa-1".to_owned(), PrincipalKind::Human), ("agent-1".to_owned(), PrincipalKind::Agent)]);
    let run = |t: Option<&PairingTable>| pair("demo", &index, &left, &right, t, &who);
    let got = run(None).map_err(|e| e.code())?;
    assert_eq!(got.pairs.len(), 10);
    assert!(got.pairs.windows(2).all(|w| w[0].char_id < w[1].char_id));
    assert_eq!(got.unpaired_incumbent, ["src-10", "src-11"]);
    assert_eq!(got.unpaired_ours.len(), 2);
    assert_eq!(got.suggestions.len(), 2);
    assert!(got.suggestions.iter().all(|s| s.status == "UNCONFIRMED"));
    assert_eq!(pair("other", &index, &left, &right, None, &who).map_err(|e| e.code())?.pairs.len(), 0);
    let table = |name: &str| -> Test<PairingTable> {
        Ok(PairingTable::load(&fixture(&format!("parallel/pair/{name}.json"))?).map_err(|e| e.code())?)
    };
    let mut ok = table("table")?;
    let all = run(Some(&ok)).map_err(|e| e.code())?;
    assert_eq!(all.pairs.len(), 12);
    assert!(all.unpaired_incumbent.is_empty() && all.unpaired_ours.is_empty());
    let duplicate = table("table-dup")?;
    assert!(
        matches!(run(Some(&duplicate)),Err(PairError::Conflict{item,first,second}) if item=="src-10" && first!=second)
    );
    assert_eq!(run(Some(&table("table-agent")?)), Err(PairError::Unconfirmed { row: 1 }));
    ok.rows[0].incumbent_id = "src-00".to_owned();
    let replaced = run(Some(&ok)).map_err(|e| e.code())?;
    assert_eq!(replaced.unpaired_incumbent, ["src-10"]);
    assert_eq!(replaced.pairs.len(), 11);
    assert!(replaced.pairs.iter().any(|p| p.incumbent_id == "src-00" && p.basis == Basis::Table));
    assert_eq!(original, (left, right));
    Ok(())
}

fn bits(x: f64) -> CValue {
    CValue::Str(format!("{:016x}", x.to_bits()))
}

#[test]
fn independent_comparison_vectors_match_every_bit() -> Test {
    let cases = json("parallel/diff/cases.json")?;
    let cases = rows(&cases)?;
    assert_eq!(cases.len(), 40);
    for case in cases {
        let unit = Unit::from_symbol(string(case, "unit")?).ok_or("unit")?;
        let si = if matches!(unit, Unit::Length(_)) { "si:m" } else { "si:rad" };
        let incumbent = AuthoredQuantity::parse(string(case, "text")?, unit)?;
        let width = num(get(case, "width")?)?;
        let zone = match num(get(case, "zone")?)? as u8 {
            0 => ZoneWidth::Limits { lower: -width / 2.0, upper: width / 2.0 },
            1 => ZoneWidth::Limits { lower: 0.0, upper: width },
            _ => ZoneWidth::Geometric(width),
        };
        let pair = PairInputs {
            incumbent,
            ours: Quantity::new(num(get(case, "ours")?)?, si)?,
            zone: Some(zone),
            incumbent_decision: decision(get(case, "other")?)?,
            our_decision: decision(get(case, "our")?)?,
        };
        let out = diff(pair, num(get(case, "threshold")?)?).map_err(|e| e.code())?;
        assert_eq!(out.status, Status::Compared);
        let got = [
            out.incumbent_si.value(),
            out.ours_si.value(),
            out.signed.ok_or("signed")?,
            out.abs.ok_or("abs")?,
            out.fraction.ok_or("fraction")?,
        ];
        assert_eq!(got.map(bits), rows(get(case, "bits")?)?);
        let flags: Vec<_> = out.flags.iter().map(|f| CValue::Str(f.as_str().to_owned())).collect();
        assert_eq!(flags, rows(get(case, "flags")?)?);
    }
    Ok(())
}

#[test]
fn strict_boundary_no_tolerance_incomparable_and_invalid() -> Test {
    let mut pair = PairInputs {
        incumbent: AuthoredQuantity::parse("0.0", Unit::from_symbol("m").ok_or("unit")?)?,
        ours: Quantity::new(0.125, "si:m")?,
        zone: Some(ZoneWidth::Geometric(1.0)),
        incumbent_decision: Outcome::Conforms,
        our_decision: Outcome::Conforms,
    };
    assert!(diff(pair.clone(), 0.125).map_err(|e| e.code())?.flags.is_empty());
    for bad in [0.0, -1.0, 1.1, f64::NAN, f64::INFINITY] {
        assert_eq!(diff(pair.clone(), bad), Err(DiffError));
    }
    for width in [0.0, -0.1, f64::NAN, f64::INFINITY] {
        pair.zone = Some(ZoneWidth::Geometric(width));
        let no = diff(pair.clone(), DEFAULT_THRESHOLD).map_err(|e| e.code())?;
        assert_eq!(no.status, Status::NoTolerance);
        assert!(no.flags.contains(&FlagReason::NoTolerance));
        assert_eq!((no.signed, no.abs, no.fraction), (None, Some(0.125), None));
    }
    pair.ours = Quantity::new(0.125, "si:rad")?;
    let mixed = diff(pair, 1.0).map_err(|e| e.code())?;
    assert_eq!(mixed.status, Status::Incomparable);
    assert!(mixed.flags.contains(&FlagReason::Incomparable));
    assert_eq!((mixed.signed, mixed.abs, mixed.fraction), (None, None, None));
    Ok(())
}

fn summary_bits(s: Summary) -> Test<CValue> {
    let mut fields = vec![CValue::Num(s.n as f64)];
    for x in [s.mean, s.sd, s.lower, s.upper] {
        fields.push(bits(x.value().ok_or("statistic")?));
    }
    Ok(CValue::Arr(fields))
}

#[test]
fn sixty_shuffled_study_pairs() -> Test {
    let mut pairs = Vec::new();
    for row in rows(&json("study/stats/pairs.json")?)? {
        pairs.push(StudyPair {
            pair_id: string(row, "id")?.into(),
            char_type: string(row, "kind")?.into(),
            quantity_kind: string(row, "qty")?.into(),
            diff_si: Some(num(get(row, "si")?)?),
            diff_fraction: Some(num(get(row, "fraction")?)?),
            our_decision: decision(get(row, "our")?)?,
            other_decision: decision(get(row, "other")?)?,
            status: Status::Compared,
        });
    }
    assert_eq!(pairs.len(), 60);
    let result = agreement(&pairs)?;
    pairs.reverse();
    assert_eq!(result, agreement(&pairs)?);
    assert_eq!(result.len(), 3);
    for (group, want) in result.iter().zip(rows(&json("study/stats/expected.json")?)?) {
        assert_eq!(group.char_type, string(want, "kind")?);
        assert_eq!(group.quantity_kind, string(want, "qty")?);
        assert_eq!(&summary_bits(group.si)?, get(want, "si")?);
        assert_eq!(&summary_bits(group.fraction)?, get(want, "fraction")?);
        assert_eq!(&bits(group.agreement.value().ok_or("rate")?), get(want, "rate")?);
        assert_eq!(group.undecided, 10);
    }
    Ok(())
}

#[test]
fn exclusions_and_insufficient_data() -> Test {
    let mut pairs: Vec<_> = (0..7)
        .map(|i| StudyPair {
            pair_id: i.to_string(),
            char_type: "Position".into(),
            quantity_kind: "length".into(),
            diff_si: Some(2.0),
            diff_fraction: Some(0.25),
            our_decision: Outcome::Conforms,
            other_decision: match i {
                0..4 => Outcome::Conforms,
                4 => Outcome::Nonconforms,
                _ => Outcome::NotDecidable,
            },
            status: Status::Compared,
        })
        .collect();
    pairs[1].status = Status::NoTolerance;
    pairs[2].status = Status::Incomparable;
    let all = agreement(&pairs)?;
    let g = all.first().ok_or("empty")?;
    assert_eq!(g.agreement.value(), Some(0.8));
    assert_eq!((g.undecided, g.excluded_no_tolerance, g.excluded_incomparable), (2, 1, 1));
    assert_eq!((g.si.n, g.fraction.n), (6, 5));
    let one = agreement(&pairs[6..])?;
    let g = one.first().ok_or("empty")?;
    assert_eq!((g.si.n, g.si.mean.value()), (1, Some(2.0)));
    for x in [g.si.sd, g.si.lower, g.si.upper, g.fraction.sd, g.agreement] {
        assert_eq!(x.status(), Some("INSUFFICIENT_DATA"));
    }
    pairs[0].diff_si = Some(f64::NAN);
    assert_eq!(agreement(&pairs), Err("stats.non_finite"));
    Ok(())
}
