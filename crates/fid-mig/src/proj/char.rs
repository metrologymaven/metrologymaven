//! MIG.PROJ.CHAR. Map reader-selected QIF, DMIS output and CSV records.
//! Only an export's explicit standard reference can select a governing
//! specification. Bind it to a caller-supplied, published defaults profile.
//! No plan or tenant defaults are inherited by imported characteristics.

use super::{
    maprep::{Locator, MapItem, Reason},
    profile::{MappingProfile, RecordMapping},
    xid::{ExternalId, Kind, XidIndex},
};
use fid_canon::CValue;
use fid_gdt::{
    chars::{
        dprof::{Branch, DprofState, ProfileRef},
        model::{
            charac::{AngleLimits, Item, LengthLimits},
            enums::{MaterialModifier, PrecedenceRank},
            fcf::{DatumPrecedence, DatumTarget, ZoneDetail, ZoneShape},
            Angle, Characteristic, CharacteristicKind, CharacteristicParts, CompositeSegment, DatumReference,
            DimensionSpec, Family, FcfParts, FeatureControlFrame, Length, QifKind, ToleranceLimits, Wire,
        },
        qpid::{write_identity, CharIdentity, QifIdentityView, Qpid, QpidAssigner, QpidSlot},
        spec::{types::dialect_wire, GoverningSpec, SetRequest, SetSpec, SpecError, SpecState, StdRef},
    },
    drf::datum::RefId,
};
use fid_geo_frame::{AuthoredQuantity, Unit};
use fid_io_reg::Principal;
use fid_io_res::trans::model::Outcome;
use fid_types::Digest;
use std::collections::BTreeMap;
use Reason::{MissingField, UnsupportedConstruct, ValueOutOfRange as Range};

#[derive(Debug)]
pub struct ImportedCharacteristic {
    pub model: Characteristic,
    pub identity: CharIdentity,
    pub external_id: ExternalId,
    pub qif: QifIdentityView,
    specs: SpecState,
}

impl ImportedCharacteristic {
    pub fn spec(&self, branch: Branch) -> Option<&GoverningSpec> {
        self.specs.governing_spec(branch, &self.model.parts().id).flatten()
    }

    /// Delegate branch selection and defaults-profile checks to GDT.CHAR.SPEC.
    pub fn set_spec(
        &mut self,
        profiles: &mut DprofState,
        principal: Principal,
        standard: &StdRef,
        defaults: &ProfileRef,
    ) -> Result<SetSpec, SpecError> {
        let request = SetRequest {
            char: self.model.parts().id.as_str(),
            dialect: dialect_wire(standard.body()),
            standards: &[&standard.to_string()],
            defaults_profile: &defaults.to_string(),
        };
        self.specs.set_governing_spec(profiles, principal, &request, false)
    }

    /// Evaluate the working record only. Proposals are invisible here.
    pub fn evaluate(&self, profiles: &DprofState, eval: impl FnOnce(&GoverningSpec) -> Outcome) -> Outcome {
        self.specs
            .evaluate(Principal::Human, self.model.parts().id.as_str(), profiles, eval)
            .unwrap_or(Outcome::NotDecidable)
    }
}

/// Profile-selected fields after decoding a source record. The file header
/// can carry a standard with an edition, e.g. std:asme:y14.5:2018.
pub struct Mapper<'a> {
    /// The importing principal selects the branch through GDT.CHAR.SPEC.
    pub principal: Principal,
    pub profile: &'a MappingProfile,
    pub source: Digest,
    pub caller_unit: Option<&'a str>,
    pub file_standard: Option<&'a str>,
    pub defaults: &'a BTreeMap<String, ProfileRef>,
}

fn refs(field: Option<&CValue>) -> Result<Vec<&str>, Reason> {
    match field {
        None | Some(CValue::Null) => Ok(Vec::new()),
        Some(CValue::Arr(a)) if a.len() <= 1024 => a
            .iter()
            .map(|v| match v {
                CValue::Str(s) => Ok(s.as_str()),
                _ => Err(Range),
            })
            .collect(),
        Some(CValue::Str(s)) if s.is_empty() => Ok(Vec::new()),
        Some(CValue::Str(s)) if s.len() <= 4096 => Ok(s.split('|').collect()),
        _ => Err(Range),
    }
}

fn dimensions(m: &RecordMapping, v: &CValue, unit: Unit, family: Family) -> Result<DimensionSpec, Reason> {
    let quantity = |k: &str| match m.select(v, k) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) if s.is_empty() => Ok(None),
        Some(CValue::Str(s)) => AuthoredQuantity::parse(s, unit).map(Some).map_err(|_| Range),
        _ => Err(Range),
    };
    let (lo, hi) = (quantity("lower")?, quantity("upper")?);
    if lo.is_none() && hi.is_none() {
        return Err(MissingField);
    }
    let limits = match family {
        Family::Linear => ToleranceLimits::Linear(LengthLimits {
            min: lo.map(Length::new).transpose().map_err(|_| Range)?,
            max: hi.map(Length::new).transpose().map_err(|_| Range)?,
            min_dual: None,
            max_dual: None,
            as_limits: true,
        }),
        Family::Angular => ToleranceLimits::Angular(AngleLimits {
            min: lo.map(Angle::new).transpose().map_err(|_| Range)?,
            max: hi.map(Angle::new).transpose().map_err(|_| Range)?,
            as_limits: true,
        }),
        _ => return Err(UnsupportedConstruct),
    };
    Ok(DimensionSpec { dimension_type: None, modifiers: None, controlled_radius: None, limits })
}

fn geometric(
    m: &RecordMapping,
    v: &CValue,
    unit: Unit,
    symbol: QifKind,
    datums: Vec<DatumReference>,
) -> Result<FeatureControlFrame, Reason> {
    let q = AuthoredQuantity::parse(m.string(v, "tolerance").ok_or(MissingField)?, unit).map_err(|_| Range)?;
    if q.si() < 0.0 {
        return Err(Range);
    }
    let tolerance = Some(Length::new(q).map_err(|_| Range)?);
    let material =
        m.select(v, "material").map(MaterialModifier::from_value).transpose().map_err(|_| UnsupportedConstruct)?;
    let zone_shape = match m.string(v, "zone_shape") {
        None => None,
        Some("diametrical") => Some(ZoneShape::Diametrical(ZoneDetail::default())),
        Some("non_diametrical") => Some(ZoneShape::NonDiametrical(ZoneDetail::default())),
        Some("planar") => Some(ZoneShape::Planar(ZoneDetail::default())),
        _ => return Err(UnsupportedConstruct),
    };
    let segment = CompositeSegment { tolerance, datums, material, zone_shape, ..Default::default() };
    FeatureControlFrame::new(FcfParts { symbol, segments: vec![segment] }).map_err(|_| UnsupportedConstruct)
}

impl Mapper<'_> {
    /// Structural profile errors fail the operation. A bad source record
    /// produces its own item, without inserting an entity in the XID index.
    pub fn map(
        &self,
        record: &CValue,
        locator: Locator,
        index: &mut XidIndex,
        assign: &mut QpidAssigner<'_>,
        profiles: &mut DprofState,
    ) -> Result<(Option<ImportedCharacteristic>, MapItem), &'static str> {
        let m = self.profile.record_types.get("characteristic").ok_or(super::profile::INVALID)?;
        let mut item = MapItem::unmapped(locator, &m.construct_id);
        match self.build(m, record, index, assign, profiles) {
            Err(reason) => {
                item.record(None, Some(reason));
                Ok((None, item))
            }
            Ok((entity, reason)) => {
                let id = index.insert(entity.external_id.clone());
                item.record(Some(id), reason);
                Ok((Some(entity), item))
            }
        }
    }

    fn build(
        &self,
        m: &RecordMapping,
        v: &CValue,
        index: &XidIndex,
        assign: &mut QpidAssigner<'_>,
        profiles: &mut DprofState,
    ) -> Result<(ImportedCharacteristic, Option<Reason>), Reason> {
        let field = |k: &str| m.string(v, k);
        let kind = *m.kind_table.get(field("kind").ok_or(MissingField)?).ok_or(UnsupportedConstruct)?;
        let ns = &self.profile.namespace;
        let external_id = ExternalId::new(ns, Kind::Characteristic, field("id").ok_or(MissingField)?, self.source)
            .map_err(|_| Reason::XidInvalid)?;
        let unit =
            m.unit.resolve(field("unit"), self.caller_unit).and_then(Unit::from_symbol).ok_or(Reason::UnitUnknown)?;
        let resolve = |name: &str| {
            index.resolve(ns, Kind::Feature, name, self.source).and_then(|id| RefId::parse(&id.to_string()))
        };
        let features = refs(m.select(v, "features"))?
            .into_iter()
            .map(|s| resolve(s).ok_or(MissingField))
            .collect::<Result<Vec<_>, _>>()?;
        let mut datums = Vec::new();
        let mut partial = None;
        for (i, id) in refs(m.select(v, "datums"))?.into_iter().enumerate() {
            let rank = PrecedenceRank::ALL.get(i).copied().ok_or(Range)?;
            if let Some(feature) = resolve(id) {
                datums.push(DatumReference {
                    precedence: DatumPrecedence::Known(rank),
                    datum: DatumTarget::NominalFeature(feature),
                });
            } else {
                partial = Some(Reason::DatumUnresolved);
            }
        }
        let (dimension, fcf) = match kind.family() {
            Family::Geometric => (None, Some(geometric(m, v, unit, kind, datums)?)),
            family if datums.is_empty() => (Some(dimensions(m, v, unit, family)?), None),
            _ => return Err(UnsupportedConstruct),
        };
        let id = external_id.entity_id().to_string();
        let qpid = Qpid::parse(field("qpid").unwrap_or(&id)).map_err(|_| Reason::XidInvalid)?;
        let identity = assign.assign(Some(qpid)).map_err(|_| Reason::XidInvalid)?;
        let mut qif = QifIdentityView::default();
        write_identity(QpidSlot::Native, &identity, &mut qif);
        external_id.attach(&mut qif).map_err(|_| Reason::XidInvalid)?;
        let parts = CharacteristicParts {
            id: identity.to_char_id().ok_or(Reason::XidInvalid)?,
            kind: CharacteristicKind::Qif(kind),
            definition: Default::default(),
            what_to_measure: None,
            dimension,
            fcf,
            nominal: None,
            item: Some(Item { features, ..Default::default() }),
            measurement: None,
            simultaneous_groups: Vec::new(),
            ext_attrs: Vec::new(),
        };
        let model = Characteristic::new(parts).map_err(|_| UnsupportedConstruct)?;
        model.check_limit_order().map_err(|_| Range)?;
        let mut specs = SpecState::new();
        specs
            .create_characteristic(profiles, self.principal, "migration", model.parts().id.as_str(), false)
            .map_err(|_| Range)?;
        let mut entity = ImportedCharacteristic { model, identity, external_id, qif, specs };
        let stated = match m.select(v, "standard") {
            None => self.file_standard,
            Some(CValue::Str(s)) => Some(s.as_str()),
            _ => None,
        };
        if let Some((std, defaults)) = stated.and_then(|s| Some((StdRef::parse(s).ok()?, self.defaults.get(s)?))) {
            if entity.set_spec(profiles, self.principal, &std, defaults).is_err() {
                partial.get_or_insert(Reason::DialectUnset);
            }
        } else {
            partial.get_or_insert(Reason::DialectUnset);
        }
        Ok((entity, partial))
    }
}
