//! What each `n` and `count` attribute counts (REQ-IO.QIF.GEN.FLAT-004, -008).
//!
//! Most QIF types with such an attribute are a plain list: one repeated child and nothing else.
//! Those link by themselves. [`QIF3_RULES`] states the rest, each as the attribute's
//! documentation in the DMSC QIF 3.0 schema defines it, because the structure alone does not
//! tell: `IfThenElseFeatureRulesType/@n`, for one, counts the repeated rules and the single
//! `Else` as well. Every row is checked against the schema before it is used.

use std::collections::BTreeMap;

use fid_qif_ir::{CountTarget, CountedSize, IrParticle, IrQName, TypeDef, TypeKind};

use crate::flat::collect_direct_element_names;
use crate::parse::XS_NS;

/// Namespace that [`QIF3_RULES`] applies to.
pub const QIF3_NS: &str = "http://qifstandards.org/xsd/qif3";

/// One row's meaning. Names are local names in [`QIF3_NS`]; attributes have no namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleSpec {
    /// The number of child elements with any of these names, or in the substitution group of one.
    Children(&'static [&'static str]),
    /// The same, with the children that the documentation leaves out of the count. Together they
    /// name every child, so a new child in the schema fails the build.
    ChildrenBut(&'static [&'static str], &'static [&'static str]),
    /// The type's own text is a list of `count * per` values.
    Text { per: u64 },
    /// The type's own base64 text holds `count` bytes, times the named attribute if there is one.
    Bytes { size_attribute: Option<&'static str> },
    /// Each of these elements that is present holds `count * per` entries: list values in its
    /// text, or the value of the named count attribute. A path has one or two names.
    Sizes(&'static [(&'static [&'static str], Option<&'static str>, u64)]),
}

/// `(type, attribute, rule)` for QIF 3.0, sorted by type.
pub const QIF3_RULES: &[(&str, &str, RuleSpec)] = &[
    (
        "AbsoluteLimitsByUnitType",
        "n",
        RuleSpec::Children(&[
            "LinearLimit",
            "AngularLimit",
            "AreaLimit",
            "ForceLimit",
            "MassLimit",
            "PressureLimit",
            "SpeedLimit",
            "TemperatureLimit",
            "TimeLimit",
            "UserDefinedUnitLimit",
        ]),
    ),
    (
        "AbsoluteMeasurementsByUnitType",
        "n",
        RuleSpec::Children(&[
            "LinearMeasurement",
            "AngularMeasurement",
            "AreaMeasurement",
            "ForceMeasurement",
            "MassMeasurement",
            "PressureMeasurement",
            "SpeedMeasurement",
            "TemperatureMeasurement",
            "TimeMeasurement",
            "UserDefinedUnitMeasurement",
        ]),
    ),
    ("AlignmentOperationsType", "n", RuleSpec::ChildrenBut(&["AlignmentOperation"], &["BaseCoordinateSystemId"])),
    ("ArrayBinaryType", "count", RuleSpec::Bytes { size_attribute: Some("sizeElement") }),
    ("ArrayDoubleType", "count", RuleSpec::Text { per: 1 }),
    ("ArrayI2Type", "count", RuleSpec::Text { per: 2 }),
    ("ArrayI3Type", "count", RuleSpec::Text { per: 3 }),
    ("ArrayIntType", "count", RuleSpec::Text { per: 1 }),
    ("ArrayNaturalType", "count", RuleSpec::Text { per: 1 }),
    ("ArrayPoint2dType", "count", RuleSpec::Text { per: 2 }),
    ("ArrayPointType", "count", RuleSpec::Text { per: 3 }),
    ("ArrayUnitVectorType", "count", RuleSpec::Text { per: 3 }),
    ("ArrayUnsignedByteType", "count", RuleSpec::Text { per: 1 }),
    ("BestFitAlignmentOperationType", "n", RuleSpec::ChildrenBut(&["BaseFeature"], &["DegreesOfFreedom"])),
    ("BinaryDataType", "count", RuleSpec::Bytes { size_attribute: None }),
    // `ReducedDatum` is a qualifier of the compound datum, not one of its datums.
    ("CompoundDatumType", "n", RuleSpec::ChildrenBut(&["Datum"], &["ReducedDatum"])),
    (
        "CriteriaByUnitType",
        "n",
        RuleSpec::Children(&[
            "LinearCriterion",
            "AngularCriterion",
            "AreaCriterion",
            "ForceCriterion",
            "MassCriterion",
            "PressureCriterion",
            "SpeedCriterion",
            "TemperatureCriterion",
            "TimeCriterion",
            "UserDefinedUnitCriterion",
        ]),
    ),
    ("DegreesOfFreedomType", "n", RuleSpec::Children(&["DegreeOfFreedom", "ISODegreeOfFreedom"])),
    ("FunctionDiscreteType", "n", RuleSpec::Sizes(&[(&["DomainValues"], None, 1), (&["RangeValues"], None, 1)])),
    ("IfThenElseFeatureRulesType", "n", RuleSpec::Children(&["IfThenFeatureRule", "Else"])),
    // `Id`, the id of the external document, is not one of the references.
    ("ListQIFReferenceType", "n", RuleSpec::Sizes(&[(&["Ids"], None, 1), (&["XIds"], None, 1)])),
    ("MaxFeatureRulesType", "n", RuleSpec::Children(&["IfThenFeatureRule", "Else"])),
    (
        "MeasuredPointSetType",
        "count",
        // The mesh (`PointIndices`, `BinaryPointIndices`) is sized by `NumberOfFacets` instead.
        RuleSpec::Sizes(&[
            (&["Points"], None, 3),
            (&["BinaryPoints"], Some("count"), 3),
            (&["Normals"], None, 3),
            (&["BinaryNormals"], Some("count"), 3),
            (&["Compensations"], None, 1),
            (&["BinaryCompensated"], Some("count"), 1),
            (&["ProbeRadii"], None, 1),
            (&["BinaryProbeRadii"], Some("count"), 1),
            (&["SensorIds"], Some("n"), 1),
            (&["BinarySensorIds", "Ids"], Some("count"), 1),
            (&["BinarySensorIds", "XIds"], Some("count"), 1),
            (&["TipIds"], Some("n"), 1),
            (&["BinaryTipIds", "Ids"], Some("count"), 1),
            (&["BinaryTipIds", "XIds"], Some("count"), 1),
            (&["MeasurePointNominalIds"], Some("n"), 1),
            (&["BinaryMeasurePointNominalIds", "Ids"], Some("count"), 1),
            (&["BinaryMeasurePointNominalIds", "XIds"], Some("count"), 1),
            (&["TimeStamps"], None, 1),
            (&["Quality"], None, 1),
            (&["BinaryQuality"], Some("count"), 1),
            (&["Deviations"], None, 1),
            (&["BinaryDeviations"], Some("count"), 1),
            (&["Colors"], None, 3),
            (&["BinaryColors"], Some("count"), 3),
        ]),
    ),
    (
        "OtherUnitsType",
        "n",
        RuleSpec::Children(&[
            "AreaUnit",
            "AngularUnit",
            "ForceUnit",
            "LinearUnit",
            "MassUnit",
            "PressureUnit",
            "SpeedUnit",
            "TemperatureUnit",
            "TimeUnit",
        ]),
    ),
    (
        "RulesUnitsType",
        "n",
        RuleSpec::Children(&[
            "AreaUnit",
            "AngularUnit",
            "ForceUnit",
            "LinearUnit",
            "MassUnit",
            "PressureUnit",
            "SpeedUnit",
            "TemperatureUnit",
            "TimeUnit",
        ]),
    ),
];

fn qif(local: &str) -> IrQName {
    IrQName::new(Some(QIF3_NS.to_string()), local)
}

/// The table's target for `attribute` of `owner`, checked against `types`. `None` when the table
/// has no row; `Some(Err(reason))` when the row does not fit the schema.
pub(crate) fn table_target(
    owner: &TypeDef,
    attribute: &IrQName,
    types: &BTreeMap<String, TypeDef>,
) -> Option<Result<CountTarget, String>> {
    if owner.name.ns.as_deref() != Some(QIF3_NS) || attribute.ns.is_some() {
        return None;
    }
    let (.., spec) = QIF3_RULES.iter().find(|(t, a, _)| *t == owner.name.local && *a == attribute.local)?;
    Some(resolve(owner, *spec, types))
}

fn resolve(owner: &TypeDef, spec: RuleSpec, types: &BTreeMap<String, TypeDef>) -> Result<CountTarget, String> {
    match spec {
        RuleSpec::Children(names) => children(owner, names, &[], types),
        RuleSpec::ChildrenBut(names, others) => children(owner, names, others, types),
        RuleSpec::Text { per } if holds_list(owner, types) => Ok(CountTarget::Text { per }),
        RuleSpec::Text { .. } => Err("rule needs list text".to_string()),
        RuleSpec::Bytes { size_attribute } => {
            let base64 = IrQName::new(Some(XS_NS.to_string()), "base64Binary");
            if owner.simple_base.as_ref() != Some(&base64) {
                return Err("rule needs base64 text".to_string());
            }
            match size_attribute {
                Some(a) if !has_attribute(owner, a) => Err(format!("rule names attribute `{a}`, not on the type")),
                a => Ok(CountTarget::Bytes { size_attribute: a.map(|a| IrQName::new(None, a)) }),
            }
        }
        RuleSpec::Sizes(rows) => {
            let mut out = Vec::with_capacity(rows.len());
            for (path, attribute, per) in rows {
                let shown = path.join("/");
                let mut at = owner;
                for step in *path {
                    at = child_type(&at.particles, &qif(step))
                        .and_then(|ty| types.get(&ty.canonical_key()))
                        .ok_or_else(|| format!("rule path `{shown}` does not exist"))?;
                }
                let fits = match attribute {
                    Some(a) => has_attribute(at, a),
                    None => holds_list(at, types),
                };
                if !fits {
                    return Err(format!("rule path `{shown}` has no list text or no such attribute"));
                }
                out.push(CountedSize {
                    path: path.iter().map(|n| qif(n)).collect(),
                    attribute: attribute.map(|a| IrQName::new(None, a)),
                    per: *per,
                });
            }
            Ok(CountTarget::Sizes(out))
        }
    }
}

fn children(
    owner: &TypeDef,
    names: &[&str],
    others: &[&str],
    types: &BTreeMap<String, TypeDef>,
) -> Result<CountTarget, String> {
    let mut all = Vec::new();
    collect_direct_element_names(&owner.particles, &mut all);
    let mut inherited = Vec::new();
    if let Some(base) = owner.base.as_ref().and_then(|b| types.get(&b.canonical_key())) {
        collect_direct_element_names(&base.particles, &mut inherited);
    }
    if let Some(n) = names.iter().chain(others).find(|n| !all.contains(&qif(n))) {
        return Err(format!("rule names `{n}`, not a child"));
    }
    let known = |c: &IrQName| inherited.contains(c) || names.iter().chain(others).any(|n| *c == qif(n));
    if let Some(c) = all.iter().find(|c| !known(c)) {
        return Err(format!("rule does not say whether `{}` is counted", c.local));
    }
    Ok(CountTarget::Children(names.iter().map(|n| qif(n)).collect()))
}

/// Type of the child element `name` at any depth of the content model.
fn child_type<'a>(particles: &'a [IrParticle], name: &IrQName) -> Option<&'a IrQName> {
    particles.iter().find_map(|p| match p {
        IrParticle::Element { name: n, ty, .. } => (n == name).then_some(ty),
        IrParticle::Sequence { items, .. } | IrParticle::Choice { items, .. } | IrParticle::All { items, .. } => {
            child_type(items, name)
        }
        IrParticle::ElementRef { .. } | IrParticle::Any { .. } => None,
    })
}

fn has_attribute(t: &TypeDef, name: &str) -> bool {
    t.attributes.iter().any(|a| a.name.ns.is_none() && a.name.local == name)
}

/// Whether the type's text is an `xs:list`, directly or as the base of its simple content.
fn holds_list(t: &TypeDef, types: &BTreeMap<String, TypeDef>) -> bool {
    t.kind == TypeKind::List
        || t.simple_base.as_ref().and_then(|b| types.get(&b.canonical_key())).is_some_and(|b| b.kind == TypeKind::List)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use fid_qif_ir::{IrOccurs, IrPos};

    fn ty(name: &str, kind: TypeKind, particles: Vec<IrParticle>) -> TypeDef {
        TypeDef {
            name: qif(name),
            kind,
            is_abstract: false,
            mixed: false,
            base: None,
            particles,
            attributes: Vec::new(),
            facets: Vec::new(),
            simple_base: None,
            item_type: None,
            member_types: Vec::new(),
            source: IrPos { file: "t.xsd".to_string(), line: 1, col: 1 },
        }
    }

    fn el(name: &str, of: &str) -> IrParticle {
        IrParticle::Element {
            name: qif(name),
            ty: qif(of),
            occurs: IrOccurs::ONE,
            nillable: false,
            default: None,
            fixed: None,
        }
    }

    #[test]
    fn rows_that_do_not_fit_the_schema_are_refused() {
        let nested = IrParticle::Choice { occurs: IrOccurs::ONE, items: vec![el("A", "L"), el("B", "C")] };
        let owner = ty("O", TypeKind::Complex, vec![nested]);
        let types = [ty("L", TypeKind::List, Vec::new()), ty("C", TypeKind::Complex, Vec::new())]
            .into_iter()
            .map(|t| (t.name.canonical_key(), t))
            .collect();
        let get = |spec| resolve(&owner, spec, &types);

        assert_eq!(get(RuleSpec::Children(&["A", "B"])).unwrap(), CountTarget::Children(vec![qif("A"), qif("B")]));
        assert_eq!(get(RuleSpec::ChildrenBut(&["A"], &["B"])).unwrap(), CountTarget::Children(vec![qif("A")]));
        let one = CountedSize { path: vec![qif("A")], attribute: None, per: 3 };
        assert_eq!(get(RuleSpec::Sizes(&[(&["A"], None, 3)])).unwrap(), CountTarget::Sizes(vec![one]));
        for bad in [
            RuleSpec::Children(&["A", "B", "X"]),
            RuleSpec::Children(&["A"]),
            RuleSpec::ChildrenBut(&["A"], &["X"]),
            RuleSpec::Text { per: 1 },
            RuleSpec::Bytes { size_attribute: None },
            RuleSpec::Sizes(&[(&["X"], None, 1)]),
            RuleSpec::Sizes(&[(&["A", "X"], None, 1)]),
            RuleSpec::Sizes(&[(&["B"], None, 1)]),
            RuleSpec::Sizes(&[(&["A"], Some("n"), 1)]),
        ] {
            assert!(get(bad).is_err(), "{bad:?}");
        }
    }
}
