//! The reader: classify, index the link entities, build the items, link presentations.

use crate::callouts::{blocks, lines, plain, raw, Block};
use crate::names::{self, Class};
use crate::{
    CalloutKind, LooseKind, PmiBound, PmiCallout, PmiClass, PmiError, PmiGraph, PmiItem, PmiKind, PmiLoose, PmiNote,
    PmiOptions, PmiPlacement, PmiPlane, PmiRadius, PmiRelation, PmiText, PmiValue, ValueUnit, IDENT_COST, INDEX_COST,
    ITEM_COST, LINK_COST, PARAM_COST, VALUE_COST,
};
use fid_io_step::{defined_unit, DefinedUnit, Instance, P21File, Param, StepHeaderInfo, StepText};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

/// Bytes charged for the decimal form of an integer value (an i64 has at most 20).
const MAX_INT_TEXT: u64 = 20;

/// Reads the PMI graph of `file` with the default bounds.
pub fn read_pmi(file: &P21File, header: &StepHeaderInfo) -> Result<PmiGraph, PmiError> {
    read_pmi_with(file, header, &PmiOptions::default())
}

/// Reads the PMI graph of `file` within `opts`.
pub fn read_pmi_with(file: &P21File, header: &StepHeaderInfo, opts: &PmiOptions) -> Result<PmiGraph, PmiError> {
    let mut meter = Meter::new(opts);
    let idx = Index::build(file, opts, &mut meter)?;
    let mut ctx = Ctx { file, header, idx: &idx, meter: &mut meter };
    let mut items = BTreeMap::new();
    for (&n, &class) in &idx.classes {
        ctx.meter.step(1)?;
        let Some(inst) = file.data.get(&n) else { continue };
        let mut item = ctx.new_item(inst, class)?;
        match class {
            Class::Supported(kind) => {
                ctx.scan(inst, &mut item, true)?;
                if kind == PmiKind::DimensionRepresentation {
                    ctx.representation_values(inst, &mut item)?;
                }
                if kind == PmiKind::DatumTarget {
                    for &rep in idx.shapes.get(&n).into_iter().flatten() {
                        ctx.representation(rep, &mut item)?;
                    }
                }
                if let Some(by) = idx.defining(kind, n) {
                    for &by in by {
                        ctx.meter.step(1)?;
                        ctx.push(&mut item.defined_by, by)?;
                    }
                }
                for &m in idx.members(inst).into_iter().flatten() {
                    ctx.meter.step(1)?;
                    if !idx.is_datum_or_target(m) {
                        ctx.push(&mut item.members, m)?;
                    }
                }
                ctx.relations(inst, &mut item)?;
                if kind.has_geometry() {
                    ctx.closure(n, &mut item)?;
                }
            }
            Class::Unsupported(..) => ctx.scan(inst, &mut item, false)?,
            Class::Presentation | Class::NotPmi => {}
        }
        items.insert(n, item);
    }
    ctx.associations(&mut items)?;
    for item in items.values_mut() {
        for list in [
            &mut item.links,
            &mut item.link_unresolved,
            &mut item.link_gaps,
            &mut item.refs,
            &mut item.presented_by,
            &mut item.defined_by,
            &mut item.members,
        ] {
            list.sort_unstable();
            list.dedup();
        }
        if item.kind == PmiKind::Presentation && item.class != PmiClass::Unsupported {
            item.class = if item.refs.is_empty() { PmiClass::GraphicOnly } else { PmiClass::Semantic };
        }
    }
    let loose = ctx.loose(&items)?;
    let (mut texts, mut callouts) = ctx.texts()?;
    ctx.callouts(&items, &mut callouts, &mut texts)?;
    let proposed_context = crate::context::propose(file, header, ctx.meter)?;
    let unit = |c: Option<u64>| {
        let c = c.and_then(|c| header.contexts.get(&c));
        c.map_or(ValueUnit::Unresolved, |c| ValueUnit::Length(c.length_unit))
    };
    let radii = idx.radii.into_iter().map(|(f, (lexeme, c))| (f, PmiRadius { lexeme, unit: unit(c) })).collect();
    let planes = idx.planes.into_iter().map(|(f, (point, normal, c))| (f, PmiPlane { point, normal, unit: unit(c) }));
    let planes = planes.collect();
    let of = |c: &u64| header.contexts.get(c).map(|c| c.length_unit);
    let body_units = idx.body_contexts.iter().filter_map(of).collect();
    let by_factor = header.warnings.iter().filter(|w| w.code == "length_unit_by_factor").map(|w| w.entity);
    let mut guessed_units: BTreeSet<u64> = by_factor.collect();
    let contexts: Vec<u64> = idx.pairs.iter().filter(|(_, u)| guessed_units.contains(u)).map(|(c, _)| *c).collect();
    guessed_units.extend(contexts);
    Ok(PmiGraph {
        products: idx.products,
        texts,
        callouts,
        loose,
        items,
        radii,
        planes,
        guessed_units,
        body_units,
        body_contexts: idx.body_contexts,
        proposed_context,
    })
}

/// Allocation and work accounting.
pub(crate) struct Meter {
    alloc: u64,
    work: u64,
    opts: PmiOptions,
}

impl Meter {
    pub(crate) fn new(opts: &PmiOptions) -> Meter {
        Meter { alloc: 0, work: 0, opts: *opts }
    }

    pub(crate) fn charge(&mut self, bytes: u64) -> Result<(), PmiError> {
        self.alloc = self.alloc.saturating_add(bytes);
        if self.alloc > self.opts.max_alloc_bytes {
            return Err(PmiError::LimitExceeded { bound: PmiBound::Alloc, value: self.opts.max_alloc_bytes });
        }
        Ok(())
    }

    pub(crate) fn release(&mut self, bytes: u64) {
        self.alloc = self.alloc.saturating_sub(bytes);
    }

    pub(crate) fn step(&mut self, n: u64) -> Result<(), PmiError> {
        self.work = self.work.saturating_add(n);
        if self.work > self.opts.max_work {
            return Err(PmiError::LimitExceeded { bound: PmiBound::Work, value: self.opts.max_work });
        }
        Ok(())
    }
}

fn malformed(entity: u64, reason: &'static str) -> PmiError {
    PmiError::Malformed { entity, reason }
}

/// Attribute `i` of the part named `root` (complex form), or of the only part.
fn attr<'a>(inst: &'a Instance, root: &str, i: usize) -> Option<&'a Param> {
    let params = match inst.parts.iter().find(|(n, _)| n.as_str() == root) {
        Some((_, p)) => p,
        None => match inst.parts.as_slice() {
            [(_, p)] => p,
            _ => return None,
        },
    };
    params.get(i)
}

fn req_ref(inst: &Instance, root: &str, i: usize, reason: &'static str) -> Result<u64, PmiError> {
    match attr(inst, root, i) {
        Some(Param::Ref(n)) => Ok(*n),
        _ => Err(malformed(inst.number, reason)),
    }
}

/// Whether a name is this one, in any case and with or without spaces around it.
fn is_named(p: Option<&Param>, name: &str) -> bool {
    matches!(p, Some(Param::Str(t)) if t.len() <= 256 && raw(t).trim().eq_ignore_ascii_case(name))
}

/// Texts by the entity they are tied to, and the texts of callouts.
type Texts = (BTreeMap<u64, Vec<PmiText>>, Vec<PmiCallout>);

/// The entity numbers of a list of qualifiers.
fn references(p: Option<&Param>, entity: u64) -> Result<Vec<u64>, PmiError> {
    let Some(Param::List(list)) = p else { return Err(malformed(entity, "value_qualifier")) };
    let one = |p: &Param| if let Param::Ref(r) = p { Ok(*r) } else { Err(malformed(entity, "value_qualifier")) };
    list.iter().map(one).collect()
}

/// The description of a relationship that leads from a datum feature to the aspect it is.
fn is_same_feature(p: Option<&Param>) -> bool {
    matches!(p, Some(Param::Str(t)) if t.to_untrusted().as_display().to_string() == names::SAME_FEATURE)
}

/// Attribute `own` that the part `root` declares, which an instance of one part has at `all`.
fn declared<'a>(inst: &'a Instance, root: &str, own: usize, all: usize) -> Option<&'a Param> {
    attr(inst, root, if inst.parts.len() == 1 { all } else { own })
}

/// The surface of a face.
fn surface(file: &P21File, face: u64) -> Option<&Instance> {
    let mut face = file.data.get(&face)?;
    if has(face, "ORIENTED_FACE") {
        let Some(Param::Ref(element)) = declared(face, "ORIENTED_FACE", 0, 2) else { return None };
        face = file.data.get(element)?;
    }
    if !has_any(face, &["ADVANCED_FACE", "FACE_SURFACE"]) {
        return None;
    }
    let Some(Param::Ref(surface)) = declared(face, "FACE_SURFACE", 0, 2) else { return None };
    file.data.get(surface)
}

/// A point of the plane of a face, and its normal with length one.
fn plane(file: &P21File, face: u64) -> Option<([f64; 3], [f64; 3])> {
    let only = |i: &Instance, name: &str| i.parts.len() == 1 && has(i, name);
    let to = |p: Option<&Param>| match p {
        Some(Param::Ref(r)) => file.data.get(r),
        _ => None,
    };
    let numbers = |i: &Instance| match attr(i, "", 1) {
        Some(Param::List(l)) => match l.as_slice() {
            [Param::Real(x, _), Param::Real(y, _), Param::Real(z, _)] => Some([*x, *y, *z]),
            _ => None,
        },
        _ => None,
    };
    let surface = surface(file, face).filter(|s| has(s, "PLANE"))?;
    let place = to(declared(surface, "ELEMENTARY_SURFACE", 0, 1)).filter(|p| only(p, "AXIS2_PLACEMENT_3D"))?;
    let point = to(attr(place, "", 1)).filter(|p| only(p, "CARTESIAN_POINT")).and_then(numbers)?;
    let normal = match attr(place, "", 2) {
        Some(Param::Unset) => [0.0, 0.0, 1.0],
        axis => to(axis).filter(|p| only(p, "DIRECTION")).and_then(numbers)?,
    };
    let length = normal.iter().map(|n| n * n).sum::<f64>().sqrt();
    (length.is_normal()).then(|| (point, normal.map(|n| n / length)))
}

/// The radius of the cylinder or sphere of a face, as spelled.
fn radius(file: &P21File, face: u64) -> Option<&str> {
    let surface = surface(file, face)?;
    let kind = ["CYLINDRICAL_SURFACE", "SPHERICAL_SURFACE"].into_iter().find(|n| has(surface, n))?;
    match declared(surface, kind, 0, 2) {
        Some(Param::Real(_, Some(l))) => Some(l.as_str()),
        _ => None,
    }
}

/// Neither a face nor an edge.
fn is_other_geometry(inst: &Instance) -> bool {
    !inst.names().any(|n| {
        let n = n.as_str();
        n.ends_with("FACE") || n.ends_with("EDGE") || matches!(n, "FACE_SURFACE" | "EDGE_CURVE")
    })
}

fn has(inst: &Instance, name: &str) -> bool {
    inst.names().any(|n| n.as_str() == name)
}

fn has_any(inst: &Instance, names: &[&str]) -> bool {
    inst.names().any(|n| names.contains(&n.as_str()))
}

fn is_measure(inst: &Instance) -> bool {
    inst.names().any(|n| n.as_str().ends_with("MEASURE_WITH_UNIT"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitKind {
    Length,
    Angle,
    Other,
}

fn unit_kind(inst: &Instance) -> UnitKind {
    if has(inst, "LENGTH_UNIT") {
        return UnitKind::Length;
    }
    if has(inst, "PLANE_ANGLE_UNIT") {
        return UnitKind::Angle;
    }
    for (name, params) in &inst.parts {
        if name.as_str() != "SI_UNIT" {
            continue;
        }
        if let Some(Param::Enum(e)) = params.last() {
            match e.as_str() {
                "METRE" => return UnitKind::Length,
                "RADIAN" => return UnitKind::Angle,
                _ => {}
            }
        }
    }
    UnitKind::Other
}

/// The name of a representation or of a representation item, unless it is empty.
fn name_of(inst: &Instance) -> Option<&StepText> {
    let own = inst.parts.iter().find(|(n, _)| matches!(n.as_str(), "REPRESENTATION_ITEM" | "REPRESENTATION"));
    let params = match (own, inst.parts.as_slice()) {
        (Some((_, p)), _) | (None, [(_, p)]) => p,
        _ => return None,
    };
    match params.first() {
        Some(Param::Str(t)) if !t.is_empty() => Some(t),
        _ => None,
    }
}

/// What an entity is that is lost if no item uses it.
fn loose_kind(inst: &Instance) -> Option<LooseKind> {
    let named = || {
        name_of(inst).is_some_and(|t| {
            let t = t.to_untrusted().as_display().to_string();
            names::VALUE_NAMES.contains(&t.as_str())
        })
    };
    if has(inst, names::DIMENSION_SHAPE) {
        Some(LooseKind::Representation)
    } else if has(inst, "MEASURE_QUALIFICATION") {
        Some(LooseKind::Qualification)
    } else if has(inst, "TYPE_QUALIFIER") {
        Some(LooseKind::Qualifier)
    } else if is_measure(inst) && (has(inst, "QUALIFIED_REPRESENTATION_ITEM") || named()) {
        Some(LooseKind::Value)
    } else {
        None
    }
}

/// The members of a compound item: one list, plain or as a typed value.
fn compound_members(inst: &Instance) -> Option<&[Param]> {
    let mut p = attr(inst, "COMPOUND_REPRESENTATION_ITEM", if inst.parts.len() == 1 { 1 } else { 0 })?;
    if let Param::Typed(_, inner) = p {
        p = inner;
    }
    if let Param::List(xs) = p {
        Some(xs)
    } else {
        None
    }
}

/// The first list parameter of the `GLOBAL_UNIT_ASSIGNED_CONTEXT` part.
fn assigned_units(inst: &Instance) -> Option<&[Param]> {
    let (_, params) = inst.parts.iter().find(|(n, _)| n.as_str() == "GLOBAL_UNIT_ASSIGNED_CONTEXT")?;
    params.iter().find_map(|p| match p {
        Param::List(xs) => Some(xs.as_slice()),
        _ => None,
    })
}

/// Point and normal of a plane, and the context they are given in.
type PlaneIn = ([f64; 3], [f64; 3], Option<u64>);

/// The classification of every instance and the link-entity indexes.
struct Index {
    /// PMI items only.
    classes: BTreeMap<u64, Class>,
    /// Shape aspect (usage definition) to identified items, for the geometry usages.
    usages: BTreeMap<u64, Vec<u64>>,
    /// Associations: (definition, identified items).
    assocs: Vec<(u64, Vec<u64>)>,
    /// Shape-aspect relationships, relating to related and back.
    fwd: BTreeMap<u64, Vec<u64>>,
    rev: BTreeMap<u64, Vec<u64>>,
    /// Datum target to the aspects it lies on.
    under: BTreeMap<u64, Vec<u64>>,
    /// Datum, datum feature or datum target to all its relationships.
    relations: BTreeMap<u64, Vec<u64>>,
    /// Contexts of the representations that usages name.
    body_contexts: BTreeSet<u64>,
    /// Face to its radius and the context of the representation it was named in.
    radii: BTreeMap<u64, (Box<str>, Option<u64>)>,
    /// Face to a point and the normal of its plane, and the context as for `radii`.
    planes: BTreeMap<u64, PlaneIn>,
    /// Datum feature to the aspects that it is.
    same: BTreeMap<u64, Vec<u64>>,
    /// Product definition shape to its product definition.
    products: BTreeMap<u64, u64>,
    /// The properties that have a text, and what they are of.
    text_of: BTreeMap<u64, u64>,
    /// The properties that check a callout, and what they are of.
    callout_of: BTreeMap<u64, u64>,
    /// A property and its representation.
    text_in: Vec<(u64, u64)>,
    /// Datum target to its shape representations.
    shapes: BTreeMap<u64, Vec<u64>>,
    /// Unit entity to the lowest context assigning it, and every (context, unit) pair.
    unit_ctx: BTreeMap<u64, u64>,
    /// Value to the qualifiers that a `MEASURE_QUALIFICATION` ties to it.
    qualified: BTreeMap<u64, Vec<(u64, Vec<u64>)>>,
    pairs: BTreeSet<(u64, u64)>,
    /// Everything that REQ-IO.CAD.PMI.READ-017 lists if no item uses it, by kind and number.
    parts: BTreeSet<(LooseKind, u64)>,
}

impl Index {
    fn build(file: &P21File, opts: &PmiOptions, meter: &mut Meter) -> Result<Index, PmiError> {
        let mut idx = Index {
            classes: BTreeMap::new(),
            usages: BTreeMap::new(),
            assocs: Vec::new(),
            fwd: BTreeMap::new(),
            rev: BTreeMap::new(),
            under: BTreeMap::new(),
            relations: BTreeMap::new(),
            body_contexts: BTreeSet::new(),
            radii: BTreeMap::new(),
            planes: BTreeMap::new(),
            same: BTreeMap::new(),
            products: BTreeMap::new(),
            text_of: BTreeMap::new(),
            callout_of: BTreeMap::new(),
            text_in: Vec::new(),
            shapes: BTreeMap::new(),
            unit_ctx: BTreeMap::new(),
            qualified: BTreeMap::new(),
            pairs: BTreeSet::new(),
            parts: BTreeSet::new(),
        };
        for (&n, inst) in &file.data {
            meter.step(1)?;
            let names_cost = LINK_COST.saturating_mul(len64(inst.parts.len()));
            meter.charge(names_cost)?;
            let names: Vec<_> = inst.names().collect();
            let class = names::classify(&names);
            drop(names);
            meter.release(names_cost);
            if class != Class::NotPmi {
                if idx.classes.len() >= opts.max_items {
                    return Err(PmiError::LimitExceeded {
                        bound: PmiBound::Items,
                        value: u64::try_from(opts.max_items).unwrap_or(u64::MAX),
                    });
                }
                meter.charge(INDEX_COST)?;
                idx.classes.insert(n, class);
            }
        }
        // The properties of datum targets, and the shape representations of all properties.
        let mut properties: BTreeMap<u64, u64> = BTreeMap::new();
        let mut shapes: Vec<(u64, u64)> = Vec::new();
        for (&n, inst) in &file.data {
            meter.step(1)?;
            if idx.classes.contains_key(&n) {
                continue;
            }
            if has_any(inst, &["PROPERTY_DEFINITION", "PRODUCT_DEFINITION_SHAPE"]) {
                if let Some(Param::Ref(of)) = attr(inst, "PROPERTY_DEFINITION", 2) {
                    if idx.classes.get(of) == Some(&Class::Supported(PmiKind::DatumTarget)) {
                        meter.charge(INDEX_COST)?;
                        properties.insert(n, *of);
                    }
                    if has(inst, "PRODUCT_DEFINITION_SHAPE") {
                        meter.charge(INDEX_COST)?;
                        idx.products.insert(n, *of);
                    }
                    let name = attr(inst, "PROPERTY_DEFINITION", 0);
                    if is_named(name, names::TEXT_PROPERTY) {
                        meter.charge(INDEX_COST)?;
                        idx.text_of.insert(n, *of);
                    } else if is_named(name, names::VALIDATION_PROPERTY) {
                        meter.charge(INDEX_COST)?;
                        idx.callout_of.insert(n, *of);
                    }
                }
            } else if has(inst, "SHAPE_DEFINITION_REPRESENTATION") {
                let of = |i| attr(inst, "PROPERTY_DEFINITION_REPRESENTATION", i);
                if let (Some(Param::Ref(property)), Some(Param::Ref(rep))) = (of(0), of(1)) {
                    meter.charge(LINK_COST)?;
                    shapes.push((*property, *rep));
                }
            } else if has(inst, "PROPERTY_DEFINITION_REPRESENTATION") {
                let of = |i| attr(inst, "PROPERTY_DEFINITION_REPRESENTATION", i);
                if let (Some(Param::Ref(property)), Some(Param::Ref(rep))) = (of(0), of(1)) {
                    meter.charge(LINK_COST)?;
                    idx.text_in.push((*property, *rep));
                }
            }
            if has_any(inst, names::USAGE_NAMES) {
                let def = req_ref(inst, names::USAGE_ROOT, 2, "usage_definition")?;
                let named = match attr(inst, names::USAGE_ROOT, 4) {
                    // The set or list of the schema, with its type written out.
                    Some(Param::Typed(t, list)) if names::ITEM_LISTS.contains(&t.as_str()) => Some(&**list),
                    other => other,
                };
                let items = match named {
                    Some(Param::Ref(x)) => {
                        meter.charge(INDEX_COST.saturating_add(LINK_COST))?;
                        vec![*x]
                    }
                    Some(Param::List(xs)) => {
                        meter.step(len64(xs.len()))?;
                        meter.charge(INDEX_COST.saturating_add(LINK_COST.saturating_mul(len64(xs.len()))))?;
                        let mut out = Vec::with_capacity(xs.len());
                        for x in xs {
                            match x {
                                Param::Ref(x) => out.push(*x),
                                _ => return Err(malformed(n, "usage_item")),
                            }
                        }
                        out
                    }
                    _ => return Err(malformed(n, "usage_item")),
                };
                if has_any(inst, names::ASSOCIATION_NAMES) {
                    idx.assocs.push((def, items));
                } else {
                    let rep = match attr(inst, names::USAGE_ROOT, 3) {
                        Some(Param::Ref(r)) => file.data.get(r),
                        _ => None,
                    };
                    let context = match rep.and_then(|r| attr(r, "REPRESENTATION", 2)) {
                        Some(Param::Ref(c)) => Some(*c),
                        _ => None,
                    };
                    if let Some(c) = context {
                        if idx.body_contexts.insert(c) {
                            meter.charge(INDEX_COST)?;
                        }
                    }
                    for &face in &items {
                        meter.step(1)?;
                        if let Some((p, n)) = plane(file, face) {
                            if idx.planes.insert(face, (p, n, context)).is_none() {
                                meter.charge(INDEX_COST.saturating_mul(2))?;
                            }
                        }
                        if let Some(r) = radius(file, face).filter(|_| !idx.radii.contains_key(&face)) {
                            meter.charge(INDEX_COST.saturating_add(len64(r.len())))?;
                            idx.radii.insert(face, (Box::from(r), context));
                        }
                    }
                    idx.usages.entry(def).or_default().extend(items);
                }
            } else if has_any(inst, names::RELATIONSHIPS) {
                let a = req_ref(inst, "SHAPE_ASPECT_RELATIONSHIP", 2, "relationship_relating")?;
                let b = req_ref(inst, "SHAPE_ASPECT_RELATIONSHIP", 3, "relationship_related")?;
                meter.charge(INDEX_COST.saturating_mul(2))?;
                let same = is_same_feature(attr(inst, "SHAPE_ASPECT_RELATIONSHIP", 1));
                let is_feature = |n: u64| match idx.classes.get(&n) {
                    Some(Class::Supported(PmiKind::DatumFeature)) => true,
                    Some(Class::Supported(_)) => file.data.get(&n).is_some_and(|i| has(i, names::SIZE_AND_DATUM)),
                    _ => false,
                };
                let known = [a, b].map(|n| is_feature(n) || idx.is_datum_or_target(n));
                let feature = is_feature(a);
                for (n, known) in [a, b].into_iter().zip(known) {
                    if known {
                        meter.charge(INDEX_COST)?;
                        idx.relations.entry(n).or_default().push(inst.number);
                    }
                }
                if has(inst, names::FEATURE_FOR_TARGET) {
                    meter.charge(INDEX_COST)?;
                    idx.under.entry(b).or_default().push(a);
                }
                if same && feature {
                    meter.charge(INDEX_COST)?;
                    idx.same.entry(a).or_default().push(b);
                }
                idx.fwd.entry(a).or_default().push(b);
                idx.rev.entry(b).or_default().push(a);
            }
            if let Some(kind) = loose_kind(inst) {
                meter.charge(INDEX_COST)?;
                idx.parts.insert((kind, n));
            }
            if has(inst, "MEASURE_QUALIFICATION") {
                let value = req_ref(inst, "MEASURE_QUALIFICATION", 2, "value_qualifier")?;
                let list = references(attr(inst, "MEASURE_QUALIFICATION", 3), n)?;
                meter.step(len64(list.len()))?;
                meter.charge(INDEX_COST.saturating_add(LINK_COST.saturating_mul(len64(list.len()))))?;
                idx.qualified.entry(value).or_default().push((n, list));
            }
            if let Some(units) = assigned_units(inst) {
                for u in units {
                    meter.step(1)?;
                    if let Param::Ref(u) = u {
                        meter.charge(INDEX_COST.saturating_mul(2))?;
                        idx.pairs.insert((n, *u));
                        let e = idx.unit_ctx.entry(*u).or_insert(n);
                        if n < *e {
                            *e = n;
                        }
                    }
                }
            }
        }
        for (property, rep) in shapes {
            meter.step(1)?;
            // The property of a target, or the target itself.
            let direct =
                Some(&property).filter(|p| idx.classes.get(p) == Some(&Class::Supported(PmiKind::DatumTarget)));
            if let Some(&target) = properties.get(&property).or(direct) {
                meter.charge(INDEX_COST)?;
                idx.shapes.entry(target).or_default().push(rep);
            }
        }
        Ok(idx)
    }

    fn is_datum_or_target(&self, n: u64) -> bool {
        matches!(self.classes.get(&n), Some(Class::Supported(PmiKind::Datum | PmiKind::DatumTarget)))
    }

    /// What establishes a datum, or what a datum target lies on.
    fn defining(&self, kind: PmiKind, n: u64) -> Option<&Vec<u64>> {
        match kind {
            PmiKind::Datum => self.rev.get(&n),
            PmiKind::DatumTarget => self.under.get(&n),
            _ => None,
        }
    }

    /// The aspects that a group has as members, or that a datum feature is.
    fn members(&self, inst: &Instance) -> Option<&Vec<u64>> {
        let index = if has_any(inst, names::COMPOSITE_ASPECTS) { &self.fwd } else { &self.same };
        index.get(&inst.number)
    }

    fn is_presentation(&self, n: u64) -> bool {
        matches!(self.classes.get(&n), Some(Class::Presentation))
    }
}

fn len64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

struct Ctx<'a> {
    file: &'a P21File,
    header: &'a StepHeaderInfo,
    idx: &'a Index,
    meter: &'a mut Meter,
}

impl Ctx<'_> {
    fn defined(&self, n: u64) -> bool {
        self.file.data.contains_key(&n)
    }

    fn push(&mut self, list: &mut Vec<u64>, n: u64) -> Result<(), PmiError> {
        self.meter.charge(LINK_COST)?;
        list.push(n);
        Ok(())
    }

    fn new_item(&mut self, inst: &Instance, class: Class) -> Result<PmiItem, PmiError> {
        let (class, kind, unsupported) = match class {
            Class::Supported(k) => (PmiClass::Semantic, k, None),
            Class::Unsupported(k, r) => (PmiClass::Unsupported, k, Some(r)),
            Class::Presentation | Class::NotPmi => (PmiClass::GraphicOnly, PmiKind::Presentation, None),
        };
        self.meter.charge(ITEM_COST)?;
        self.meter.charge(IDENT_COST.saturating_mul(len64(inst.parts.len())))?;
        let types: Vec<_> = inst.names().cloned().collect();
        // Charge the raw copy before making it: every parameter node and its text.
        let mut stack: Vec<&Param> = Vec::new();
        for (_, params) in &inst.parts {
            self.meter.charge(IDENT_COST)?;
            stack.extend(params.iter());
            while let Some(p) = stack.pop() {
                self.meter.step(1)?;
                let text = match p {
                    Param::Str(t) => len64(t.len()),
                    Param::Bin(b) => len64(b.hex_digits().len()),
                    Param::Real(_, Some(l)) => len64(l.as_str().len()),
                    Param::Typed(_, inner) => {
                        stack.push(inner);
                        0
                    }
                    Param::List(xs) => {
                        stack.extend(xs.iter());
                        0
                    }
                    _ => 0,
                };
                self.meter.charge(PARAM_COST.saturating_add(text))?;
            }
        }
        Ok(PmiItem {
            entity: inst.number,
            types,
            class,
            kind,
            unsupported,
            links: Vec::new(),
            link_unresolved: Vec::new(),
            link_gaps: Vec::new(),
            refs: Vec::new(),
            presented_by: Vec::new(),
            defined_by: Vec::new(),
            members: Vec::new(),
            relations: Vec::new(),
            placements: Vec::new(),
            values: Vec::new(),
            notes: Vec::new(),
            raw: inst.parts.clone(),
        })
    }

    /// Every reference in the instance's parameters, in depth-first pre-order: undefined
    /// numbers to `link_unresolved`, PMI items to `refs`, measures to `values`.
    fn scan(&mut self, inst: &Instance, item: &mut PmiItem, with_values: bool) -> Result<(), PmiError> {
        let file = self.file;
        let mut stack: Vec<&Param> = Vec::new();
        for (_, params) in inst.parts.iter().rev() {
            stack.extend(params.iter().rev());
        }
        let mut seen = BTreeSet::new();
        let mut charged = 0u64;
        while let Some(p) = stack.pop() {
            self.meter.step(1)?;
            match p {
                Param::List(xs) => stack.extend(xs.iter().rev()),
                Param::Typed(_, inner) => stack.push(inner),
                Param::Ref(r) => {
                    let r = *r;
                    if !self.defined(r) {
                        self.push(&mut item.link_unresolved, r)?;
                    } else if self.idx.classes.contains_key(&r) {
                        self.push(&mut item.refs, r)?;
                    } else if with_values && file.data.get(&r).is_some_and(is_measure) && seen.insert(r) {
                        self.meter.charge(INDEX_COST)?;
                        charged = charged.saturating_add(INDEX_COST);
                        self.value(item, r, None)?;
                    }
                }
                _ => {}
            }
        }
        self.meter.release(charged);
        Ok(())
    }

    /// Adds the value of measure `m` unless the item already has it. `ctx` is the
    /// representation context for a dimension's representation items; otherwise the
    /// lowest context assigning the measure's unit is used.
    fn value(&mut self, item: &mut PmiItem, m: u64, ctx: Option<Option<u64>>) -> Result<(), PmiError> {
        self.meter.step(len64(item.values.len()))?;
        if item.values.iter().any(|v| v.measure == m) {
            return Ok(());
        }
        let file = self.file;
        let Some(mi) = file.data.get(&m) else { return Ok(()) };
        let vp = attr(mi, "MEASURE_WITH_UNIT", 0).ok_or_else(|| malformed(m, "measure_value"))?;
        let u = req_ref(mi, "MEASURE_WITH_UNIT", 1, "measure_unit")?;
        let (measure_type, inner) = match vp {
            Param::Typed(t, inner) => (Some(t.clone()), &**inner),
            other => (None, other),
        };
        // Charged before anything is allocated: an i64 has at most 20 decimal characters.
        let text = match inner {
            Param::Real(_, Some(l)) => len64(l.as_str().len()),
            Param::Int(_) => MAX_INT_TEXT,
            _ => 0,
        };
        let name = match mi.parts.iter().find(|(n, _)| n.as_str() == "REPRESENTATION_ITEM") {
            Some((_, p)) => p.first(),
            None => None,
        };
        let name = match name {
            Some(Param::Str(t)) if !t.is_empty() => Some(t),
            _ => None,
        };
        self.meter.charge(VALUE_COST.saturating_add(text).saturating_add(name.map_or(0, |t| len64(t.len()))))?;
        let lexeme: Option<Box<str>> = match inner {
            Param::Real(_, Some(l)) => Some(Box::from(l.as_str())),
            Param::Int(i) => Some(i.to_string().into_boxed_str()),
            _ => None,
        };
        let unit_inst = file.data.get(&u);
        if unit_inst.is_none() {
            self.push(&mut item.link_unresolved, u)?;
        }
        let unit_ctx = match ctx {
            Some(c) => c,
            None => self.idx.unit_ctx.get(&u).copied(),
        };
        let mut unit = ValueUnit::Unresolved;
        let assigned = unit_ctx.is_some_and(|c| self.idx.pairs.contains(&(c, u)));
        if !assigned {
            // Exporters write a unit entity for the values of tolerances alone.
            unit = match defined_unit(file, u) {
                Some(DefinedUnit::Length(l)) => ValueUnit::Length(l),
                Some(DefinedUnit::Angle(a)) => ValueUnit::Angle(a),
                None => ValueUnit::Unresolved,
            };
        }
        if let (Some(ui), Some(c)) = (unit_inst, unit_ctx) {
            if assigned {
                if let Some(uc) = self.header.contexts.get(&c) {
                    unit = match unit_kind(ui) {
                        UnitKind::Length => ValueUnit::Length(uc.length_unit),
                        UnitKind::Angle => uc.angle.map_or(ValueUnit::Unresolved, ValueUnit::Angle),
                        UnitKind::Other => ValueUnit::Unresolved,
                    };
                }
            }
        }
        item.values.push(PmiValue {
            measure: m,
            name: name.cloned(),
            measure_type,
            lexeme,
            unit_entity: Some(u),
            unit_ctx,
            unit,
        });
        self.qualifiers(mi, item)
    }

    /// The values of a dimensional characteristic representation's representation items.
    fn representation_values(&mut self, inst: &Instance, item: &mut PmiItem) -> Result<(), PmiError> {
        self.representation(
            req_ref(inst, "DIMENSIONAL_CHARACTERISTIC_REPRESENTATION", 1, "dimension_representation")?,
            item,
        )
    }

    /// The entries of representation `rep`: values, positions of a datum target, and notes.
    fn representation(&mut self, rep: u64, item: &mut PmiItem) -> Result<(), PmiError> {
        let file = self.file;
        let Some(ri) = file.data.get(&rep) else { return Ok(()) };
        let ctx = match attr(ri, "REPRESENTATION", 2) {
            Some(Param::Ref(c)) => Some(*c),
            _ => None,
        };
        let Some(Param::List(xs)) = attr(ri, "REPRESENTATION", 1) else {
            return Err(malformed(rep, "representation_items"));
        };
        // Compound items hold further items; each entity is visited once.
        let mut seen = BTreeSet::new();
        let mut todo: Vec<&Param> = xs.iter().rev().collect();
        let mut charged = 0u64;
        while let Some(x) = todo.pop() {
            self.meter.step(1)?;
            let Param::Ref(x) = x else { return Err(malformed(rep, "representation_items")) };
            let x = *x;
            if !seen.insert(x) {
                continue;
            }
            self.meter.charge(INDEX_COST)?;
            charged = charged.saturating_add(INDEX_COST);
            let Some(xi) = file.data.get(&x) else {
                self.push(&mut item.link_unresolved, x)?;
                continue;
            };
            if is_measure(xi) {
                self.value(item, x, Some(ctx))?;
            } else if has(xi, "COMPOUND_REPRESENTATION_ITEM") {
                let members = compound_members(xi).unwrap_or_default();
                let cost = LINK_COST.saturating_mul(len64(members.len()));
                self.meter.charge(cost)?;
                charged = charged.saturating_add(cost);
                todo.extend(members.iter().rev());
                if members.is_empty() || name_of(xi).is_some() {
                    self.note(xi, None, None, item)?;
                }
            } else if let Some(p) = self.placement(xi, ctx, item)? {
                // Two representations can share one position.
                if !item.placements.contains(&p) {
                    item.placements.push(p);
                }
            } else {
                let own = usize::from(xi.parts.len() == 1);
                self.note(xi, attr(xi, "DESCRIPTIVE_REPRESENTATION_ITEM", own), None, item)?;
            }
        }
        if name_of(ri).is_some() {
            self.note(ri, None, None, item)?;
        }
        self.meter.release(charged);
        Ok(())
    }

    /// The relationships of a datum, feature or target that give no geometry or have texts
    /// (REQ-IO.CAD.PMI.READ-013).
    fn relations(&mut self, inst: &Instance, item: &mut PmiItem) -> Result<(), PmiError> {
        let (idx, file, n) = (self.idx, self.file, inst.number);
        let group = has_any(inst, names::COMPOSITE_ASPECTS);
        for entity in idx.relations.get(&n).into_iter().flatten() {
            self.meter.step(1)?;
            let Some(ri) = file.data.get(entity) else { continue };
            let end = |i| match attr(ri, "SHAPE_ASPECT_RELATIONSHIP", i) {
                Some(Param::Ref(r)) => Some(*r),
                _ => None,
            };
            let said = |i| match attr(ri, "SHAPE_ASPECT_RELATIONSHIP", i) {
                Some(Param::Str(t)) if !t.is_empty() => Some(t),
                _ => None,
            };
            let (Some(relating), Some(related)) = (end(2), end(3)) else { continue };
            let datum = |n: u64| matches!(idx.classes.get(&n), Some(Class::Supported(PmiKind::Datum)));
            // The datum lists what leads to it; a group is not asked for by its members.
            if (relating == n && datum(related))
                || (related == n && item.kind != PmiKind::Datum && !idx.is_datum_or_target(n))
            {
                continue;
            }
            let followed = match item.kind {
                PmiKind::Datum => related == n,
                PmiKind::DatumTarget => related == n && has(ri, names::FEATURE_FOR_TARGET),
                _ if idx.is_datum_or_target(related) => false,
                _ => group || is_same_feature(attr(ri, "SHAPE_ASPECT_RELATIONSHIP", 1)),
            };
            let (name, description) = (said(0), said(1));
            if followed && name.is_none() && description.is_none() {
                continue;
            }
            let texts = [name, description].into_iter().flatten().fold(0u64, |a, t| a.saturating_add(len64(t.len())));
            self.meter.charge(ITEM_COST.saturating_add(texts))?;
            let (name, description) = (name.cloned(), description.cloned());
            item.relations.push(PmiRelation { entity: *entity, relating, related, followed, name, description });
        }
        Ok(())
    }

    /// The position of a datum target, or `None` if it is not one with three numbers for its point
    /// and each of its directions.
    fn placement(
        &mut self,
        inst: &Instance,
        ctx: Option<u64>,
        item: &mut PmiItem,
    ) -> Result<Option<PmiPlacement>, PmiError> {
        let [(name, params)] = inst.parts.as_slice() else { return Ok(None) };
        if item.kind != PmiKind::DatumTarget || name.as_str() != "AXIS2_PLACEMENT_3D" {
            return Ok(None);
        }
        let mut read = |i: usize, of: &str| -> Result<Option<Option<[Box<str>; 3]>>, PmiError> {
            let Some(Param::Ref(r)) = params.get(i) else {
                return Ok(matches!(params.get(i), Some(Param::Unset)).then_some(None));
            };
            let Some(target) = self.file.data.get(r) else {
                self.push(&mut item.link_unresolved, *r)?;
                return Ok(None);
            };
            match target.parts.as_slice() {
                [(n, p)] if n.as_str() == of => self.triple(p.get(1)).map(|t| t.map(Some)),
                _ => Ok(None),
            }
        };
        let (point, axis, side) = (read(1, "CARTESIAN_POINT")?, read(2, "DIRECTION")?, read(3, "DIRECTION")?);
        let (Some(Some(location)), Some(axis), Some(ref_direction)) = (point, axis, side) else { return Ok(None) };
        let unit = ctx.and_then(|c| self.header.contexts.get(&c));
        let unit = unit.map_or(ValueUnit::Unresolved, |u| ValueUnit::Length(u.length_unit));
        let name = match params.first() {
            Some(Param::Str(t)) if !t.is_empty() => Some(t),
            _ => None,
        };
        self.meter.charge(ITEM_COST.saturating_add(name.map_or(0, |t| len64(t.len()))))?;
        Ok(Some(PmiPlacement {
            entity: inst.number,
            name: name.cloned(),
            location,
            axis,
            ref_direction,
            unit_ctx: ctx,
            unit,
        }))
    }

    /// Three numbers as the file spells them.
    fn triple(&mut self, p: Option<&Param>) -> Result<Option<[Box<str>; 3]>, PmiError> {
        let Some(Param::List(list)) = p else { return Ok(None) };
        let [a, b, c] = list.as_slice() else { return Ok(None) };
        let mut one = |p: &Param| -> Result<Option<Box<str>>, PmiError> {
            let bytes = if let Param::Real(_, Some(l)) = p { len64(l.as_str().len()) } else { MAX_INT_TEXT };
            self.meter.charge(bytes)?;
            Ok(match p {
                Param::Real(_, Some(l)) => Some(Box::from(l.as_str())),
                Param::Int(i) => Some(i.to_string().into_boxed_str()),
                _ => None,
            })
        };
        let (Some(a), Some(b), Some(c)) = (one(a)?, one(b)?, one(c)?) else { return Ok(None) };
        Ok(Some([a, b, c]))
    }

    /// The qualifiers of a value, each with its name (REQ-IO.CAD.PMI.READ-006).
    fn qualifiers(&mut self, measure: &Instance, item: &mut PmiItem) -> Result<(), PmiError> {
        let own = measure.parts.iter().find(|(n, _)| n.as_str() == "QUALIFIED_REPRESENTATION_ITEM");
        let mut list = match own {
            Some((_, p)) => references(p.last(), measure.number)?,
            None => Vec::new(),
        };
        let file = self.file;
        for (tie, more) in self.idx.qualified.get(&measure.number).into_iter().flatten() {
            list.extend(more);
            let Some(ti) = file.data.get(tie) else { continue };
            let said = |i| match attr(ti, "MEASURE_QUALIFICATION", i) {
                Some(Param::Str(t)) if !t.is_empty() => Some(t),
                _ => None,
            };
            if said(0).is_some() || said(1).is_some() {
                self.add_note(ti, said(0), said(1), Some(measure.number), item)?;
            }
        }
        for q in list {
            self.meter.step(1)?;
            match file.data.get(&q) {
                // A type qualifier and a number format have one text each.
                Some(qi) => {
                    let text = ["TYPE_QUALIFIER", "VALUE_FORMAT_TYPE_QUALIFIER"].into_iter().find(|n| has(qi, n));
                    self.note(qi, text.and_then(|n| attr(qi, n, 0)), Some(measure.number), item)?
                }
                None => self.push(&mut item.link_unresolved, q)?,
            }
        }
        Ok(())
    }

    fn note(
        &mut self,
        inst: &Instance,
        text: Option<&Param>,
        measure: Option<u64>,
        item: &mut PmiItem,
    ) -> Result<(), PmiError> {
        let known =
            has_any(inst, &["DESCRIPTIVE_REPRESENTATION_ITEM", "TYPE_QUALIFIER", "VALUE_FORMAT_TYPE_QUALIFIER"]);
        let text = match text {
            Some(Param::Str(t)) if known => Some(t),
            _ => None,
        };
        let name = if measure.is_none() { name_of(inst) } else { None };
        self.add_note(inst, name, text, measure, item)
    }

    fn add_note(
        &mut self,
        inst: &Instance,
        name: Option<&StepText>,
        text: Option<&StepText>,
        measure: Option<u64>,
        item: &mut PmiItem,
    ) -> Result<(), PmiError> {
        let names = IDENT_COST.saturating_mul(len64(inst.parts.len()));
        let texts = [text, name].into_iter().flatten().fold(0u64, |a, t| a.saturating_add(len64(t.len())));
        self.meter.charge(ITEM_COST.saturating_add(names).saturating_add(texts))?;
        let types = inst.names().cloned().collect();
        item.notes.push(PmiNote { entity: inst.number, types, name: name.cloned(), text: text.cloned(), measure });
        Ok(())
    }

    /// The faces and edges the item's shape aspects resolve to (REQ-IO.CAD.PMI.READ-004).
    fn closure(&mut self, start: u64, item: &mut PmiItem) -> Result<(), PmiError> {
        let mut seen = BTreeSet::new();
        let mut todo = vec![start];
        let mut charged = LINK_COST;
        self.meter.charge(LINK_COST)?;
        let result = self.closure_loop(&mut seen, &mut todo, &mut charged, item);
        self.meter.release(charged);
        // Groups that hold only each other end without a gap of their own.
        if item.links.is_empty() && item.link_unresolved.is_empty() && item.link_gaps.is_empty() {
            self.push(&mut item.link_gaps, start)?;
        }
        result
    }

    fn closure_loop(
        &mut self,
        seen: &mut BTreeSet<u64>,
        todo: &mut Vec<u64>,
        charged: &mut u64,
        item: &mut PmiItem,
    ) -> Result<(), PmiError> {
        let file = self.file;
        let idx = self.idx;
        while let Some(a) = todo.pop() {
            self.meter.step(1)?;
            if !seen.insert(a) {
                continue;
            }
            self.meter.charge(INDEX_COST)?;
            *charged = charged.saturating_add(INDEX_COST);
            let Some(ai) = file.data.get(&a) else {
                self.push(&mut item.link_unresolved, a)?;
                continue;
            };
            if let Some(xs) = idx.usages.get(&a) {
                for &x in xs {
                    self.meter.step(1)?;
                    match file.data.get(&x) {
                        Some(xi) => {
                            self.push(&mut item.links, x)?;
                            if is_other_geometry(xi) {
                                self.push(&mut item.link_gaps, x)?;
                            }
                        }
                        None => self.push(&mut item.link_unresolved, x)?,
                    }
                }
            }
            let Some(Class::Supported(kind)) = idx.classes.get(&a) else {
                if idx.usages.get(&a).is_none_or(Vec::is_empty) {
                    self.push(&mut item.link_gaps, a)?;
                }
                continue;
            };
            let members = idx.members(ai);
            self.meter.step(members.map_or(0, |m| len64(m.len())))?;
            // A group that is a datum feature is tied to its datum in the same way as to its members.
            let is_member = |m: &&u64| !idx.is_datum_or_target(**m);
            let member_count = members.map_or(0, |m| m.iter().filter(is_member).count());
            let features = idx.defining(*kind, a);
            let own = match kind {
                PmiKind::Tolerance => 1,
                PmiKind::Dimension if has_any(ai, names::SIZES) => 1,
                PmiKind::Dimension => 2,
                _ => 0,
            };
            if own == 0 && member_count == 0 && features.is_none() && idx.usages.get(&a).is_none_or(Vec::is_empty) {
                self.push(&mut item.link_gaps, a)?;
            }
            let count = own + member_count + features.map_or(0, Vec::len);
            let cost = LINK_COST.saturating_mul(len64(count));
            self.meter.step(len64(count))?;
            self.meter.charge(cost)?;
            *charged = charged.saturating_add(cost);
            todo.reserve(count);
            match kind {
                PmiKind::Tolerance => todo.push(req_ref(ai, "GEOMETRIC_TOLERANCE", 3, "tolerance_target")?),
                PmiKind::Dimension if has_any(ai, names::SIZES) => {
                    let i = if ai.parts.len() == 1 && has(ai, names::SIZE_AND_DATUM) { 4 } else { 0 };
                    todo.push(req_ref(ai, "DIMENSIONAL_SIZE", i, "dimension_aspect")?)
                }
                PmiKind::Dimension => {
                    todo.push(req_ref(ai, "SHAPE_ASPECT_RELATIONSHIP", 2, "dimension_aspect")?);
                    todo.push(req_ref(ai, "SHAPE_ASPECT_RELATIONSHIP", 3, "dimension_aspect")?);
                }
                _ => {}
            }
            todo.extend(members.into_iter().flatten().filter(is_member).copied());
            todo.extend(features.into_iter().flatten().copied());
        }
        Ok(())
    }

    /// The texts that properties tie to entities (REQ-IO.CAD.PMI.READ-018), and those of callouts
    /// (REQ-IO.CAD.PMI.READ-020), which do not have their items yet.
    fn texts(&mut self) -> Result<Texts, PmiError> {
        let (idx, file) = (self.idx, self.file);
        let mut found: BTreeMap<u64, Vec<StepText>> = BTreeMap::new();
        let mut callouts = Vec::new();
        for (property, rep) in &idx.text_in {
            self.meter.step(1)?;
            let callout = idx.callout_of.get(property);
            if callout.is_none() && !idx.text_of.contains_key(property) {
                continue;
            }
            let mut texts = Vec::new();
            let Some(Param::List(list)) = file.data.get(rep).and_then(|r| attr(r, "REPRESENTATION", 1)) else {
                continue;
            };
            let mut todo: Vec<&Param> = list.iter().rev().collect();
            let mut seen = BTreeSet::new();
            while let Some(p) = todo.pop() {
                self.meter.step(1)?;
                let Param::Ref(r) = p else { continue };
                self.meter.charge(INDEX_COST)?;
                if !seen.insert(*r) {
                    continue;
                }
                let item = file.data.get(r);
                if let Some(members) =
                    item.filter(|i| has(i, "COMPOUND_REPRESENTATION_ITEM")).and_then(compound_members)
                {
                    todo.extend(members.iter().rev());
                }
                let item = item.filter(|i| has(i, "DESCRIPTIVE_REPRESENTATION_ITEM"));
                let text = item.and_then(|i| declared(i, "DESCRIPTIVE_REPRESENTATION_ITEM", 0, 1));
                if let (Some(on), Some(Param::Str(t))) = (callout, text) {
                    let name =
                        item.and_then(|i| match i.parts.iter().find(|(n, _)| n.as_str() == "REPRESENTATION_ITEM") {
                            Some((_, p)) => p.first(),
                            None => declared(i, "DESCRIPTIVE_REPRESENTATION_ITEM", 0, 0),
                        });
                    let what = match name {
                        n if is_named(n, names::CALLOUT_TEXT) => CalloutKind::Text,
                        n if is_named(n, names::CALLOUT_DATUMS) => CalloutKind::Datums,
                        _ => continue,
                    };
                    self.meter.charge(ITEM_COST.saturating_add(len64(t.len())))?;
                    callouts.push(PmiCallout { entity: *property, on: *on, about: Vec::new(), what, text: t.clone() });
                } else if let Some(Param::Str(t)) = text {
                    self.meter.charge(ITEM_COST.saturating_add(len64(t.len())))?;
                    texts.push(t.clone());
                }
            }
            if callout.is_none() {
                found.entry(*property).or_default().extend(texts);
            }
        }
        callouts.sort_by_key(|c| c.entity);
        let mut out: BTreeMap<u64, Vec<PmiText>> = BTreeMap::new();
        for (&entity, &of) in &idx.text_of {
            self.meter.charge(ITEM_COST)?;
            out.entry(of).or_default().push(PmiText { entity, texts: found.remove(&entity).unwrap_or_default() });
        }
        Ok((out, callouts))
    }

    /// Finds what the callouts are about. Words that are about shape aspects only become texts of
    /// these aspects.
    fn callouts(
        &mut self,
        items: &BTreeMap<u64, PmiItem>,
        callouts: &mut [PmiCallout],
        texts: &mut BTreeMap<u64, Vec<PmiText>>,
    ) -> Result<(), PmiError> {
        if callouts.is_empty() {
            return Ok(());
        }
        let file = self.file;
        let mut shown: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
        for (def, targets) in &self.idx.assocs {
            for t in targets.iter().filter(|_| items.contains_key(def)) {
                self.meter.step(1)?;
                self.meter.charge(INDEX_COST)?;
                shown.entry(*t).or_default().insert(*def);
            }
        }
        let mut labels = BTreeSet::new();
        for d in items.values().filter(|i| i.kind == PmiKind::Datum) {
            self.meter.step(1)?;
            let label = file.data.get(&d.entity).and_then(|i| declared(i, "DATUM", 0, 4));
            if let Some(Param::Str(t)) = label.filter(|p| matches!(p, Param::Str(t) if t.len() <= 8)) {
                self.meter.charge(INDEX_COST)?;
                labels.insert(plain(&raw(t)));
            }
        }
        // The words that an entity has already.
        let mut there: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
        for c in callouts {
            let on = file.data.get(&c.on).filter(|i| has(i, names::ITEM_WITHIN));
            let on = match on.and_then(|i| declared(i, names::ITEM_WITHIN, 0, 2)) {
                Some(Param::Ref(item)) => *item,
                _ => c.on,
            };
            let presented = items.get(&on).filter(|i| i.kind == PmiKind::Presentation);
            let about: BTreeSet<u64> = match (presented, shown.get(&on)) {
                (Some(p), more) => p.refs.iter().chain(more.into_iter().flatten()).copied().collect(),
                (None, _) if items.contains_key(&on) => BTreeSet::from([on]),
                (None, more) => more.cloned().unwrap_or_default(),
            };
            let count = len64(about.len());
            self.meter.step(count)?;
            self.meter.charge(LINK_COST.saturating_mul(count))?;
            c.about = about.into_iter().collect();
            let aspects = c.about.iter().filter(|n| {
                items.get(n).is_some_and(|i| {
                    use PmiKind::{Datum, DatumFeature, DatumTarget, ShapeAspect};
                    matches!(i.kind, ShapeAspect | DatumFeature | Datum | DatumTarget)
                })
            });
            if c.what != CalloutKind::Text || c.about.is_empty() || aspects.count() < c.about.len() {
                continue;
            }
            self.meter.step(len64(c.text.len()))?;
            let text = raw(&c.text);
            // Without the label of a datum.
            let label = |b: &&Block| b.tag != Some("DTM");
            let words: Vec<String> = blocks(&text).iter().filter(label).map(Block::words).collect();
            let words = if words.is_empty() { String::new() } else { words.join("\n") };
            let known = plain(&words);
            if known.is_empty() || labels.contains(&known) {
                continue;
            }
            for n in &c.about {
                self.meter.charge(ITEM_COST.saturating_add(len64(words.len())))?;
                let at = texts.entry(*n).or_default();
                let words_there = match there.entry(*n) {
                    Entry::Occupied(o) => o.into_mut(),
                    Entry::Vacant(v) => {
                        let mut all = BTreeSet::new();
                        for t in at.iter() {
                            let bytes = t.texts.iter().map(|t| len64(t.len())).fold(1u64, u64::saturating_add);
                            self.meter.step(bytes)?;
                            self.meter.charge(INDEX_COST.saturating_add(bytes))?;
                            all.insert(plain(&lines(&t.texts)));
                        }
                        v.insert(all)
                    }
                };
                self.meter.step(len64(known.len()))?;
                self.meter.charge(INDEX_COST.saturating_add(len64(known.len())))?;
                if words_there.insert(known.clone()) {
                    at.push(PmiText { entity: c.entity, texts: vec![StepText::new(&words)] });
                }
            }
        }
        texts.retain(|_, t| !t.is_empty());
        Ok(())
    }

    /// The parts of dimensions that no item uses (REQ-IO.CAD.PMI.READ-017).
    fn loose(&mut self, items: &BTreeMap<u64, PmiItem>) -> Result<Vec<PmiLoose>, PmiError> {
        let (idx, file) = (self.idx, self.file);
        let mut out = Vec::new();
        if idx.parts.is_empty() {
            return Ok(out);
        }
        // What the items refer to, and the values that they have.
        let (mut used, mut values) = (BTreeSet::new(), BTreeSet::new());
        for item in items.values().filter(|i| i.kind != PmiKind::Presentation) {
            let mut stack: Vec<&Param> = item.raw.iter().flat_map(|(_, p)| p).collect();
            while let Some(p) = stack.pop() {
                self.meter.step(1)?;
                match p {
                    Param::List(xs) => stack.extend(xs),
                    Param::Typed(_, inner) => stack.push(inner),
                    Param::Ref(r) => {
                        self.meter.charge(INDEX_COST)?;
                        used.insert(*r);
                    }
                    _ => {}
                }
            }
            self.told(item, &mut used, &mut values)?;
        }
        // What stands in a representation of another kind belongs to that.
        for inst in file.data.values() {
            self.meter.step(1)?;
            let other =
                inst.names().any(|n| n.as_str().ends_with("REPRESENTATION")) && !has(inst, names::DIMENSION_SHAPE);
            let Some(Param::List(list)) = attr(inst, "REPRESENTATION", 1).filter(|_| other) else { continue };
            for p in list {
                self.meter.step(1)?;
                let Param::Ref(v) = p else { continue };
                if idx.parts.contains(&(LooseKind::Value, *v)) || idx.qualified.contains_key(v) {
                    self.meter.charge(INDEX_COST.saturating_mul(2))?;
                    values.insert(*v);
                    used.insert(*v);
                    let own = file.data.get(v).and_then(|m| attr(m, "QUALIFIED_REPRESENTATION_ITEM", 0));
                    let own = if let Some(Param::List(l)) = own { l.as_slice() } else { &[] };
                    let tied = idx.qualified.get(v).into_iter().flatten().flat_map(|(_, q)| q);
                    for q in own.iter().filter_map(|p| if let Param::Ref(q) = p { Some(q) } else { None }).chain(tied) {
                        self.meter.step(1)?;
                        self.meter.charge(INDEX_COST)?;
                        used.insert(*q);
                    }
                }
            }
        }
        // In the order of the kinds, each of which can hold what comes after it.
        for &(what, n) in &idx.parts {
            self.meter.step(1)?;
            let Some(inst) = file.data.get(&n) else { continue };
            let of = match (what, attr(inst, "MEASURE_QUALIFICATION", 2)) {
                (LooseKind::Qualification, Some(Param::Ref(v))) => Some(*v),
                _ => None,
            };
            if of.map_or_else(|| used.contains(&n), |v| values.contains(&v)) {
                continue;
            }
            // Read like the parts of an item. What is not in order there is told without numbers.
            let mut held = self.new_item(inst, Class::NotPmi)?;
            let read = match (what, of) {
                (LooseKind::Representation, _) => self.representation(n, &mut held),
                (LooseKind::Value, _) => self.value(&mut held, n, None),
                (_, Some(v)) if file.data.get(&v).is_some_and(is_measure) => self.value(&mut held, v, None),
                _ => Ok(()),
            };
            match read {
                Err(e @ PmiError::LimitExceeded { .. }) => return Err(e),
                Err(PmiError::Malformed { .. }) => {}
                Ok(()) => self.told(&held, &mut used, &mut values)?,
            }
            let mut texts: Vec<StepText> =
                held.notes.iter().flat_map(|n| [&n.name, &n.text]).flatten().cloned().collect();
            let ties = match (what, attr(inst, "MEASURE_QUALIFICATION", 3)) {
                (LooseKind::Qualification, Some(Param::List(l))) => l.as_slice(),
                _ => &[],
            };
            for q in ties {
                self.meter.step(1)?;
                self.meter.charge(INDEX_COST)?;
                let Param::Ref(q) = q else { continue };
                used.insert(*q);
                // The value, if there is one, has told them.
                let text = file.data.get(q).and_then(|q| attr(q, "TYPE_QUALIFIER", 0));
                if let (Some(Param::Str(t)), true) = (text, held.values.is_empty()) {
                    self.meter.charge(ITEM_COST.saturating_add(len64(t.len())))?;
                    texts.push(t.clone());
                }
            }
            if let (LooseKind::Qualifier, Some(Param::Str(t))) = (what, attr(inst, "TYPE_QUALIFIER", 0)) {
                self.meter.charge(len64(t.len()))?;
                texts.push(t.clone());
            }
            let of_is_defined = of.is_some_and(|v| self.defined(v));
            out.push(PmiLoose { entity: n, what, types: held.types, texts, of, of_is_defined, values: held.values });
        }
        out.sort_by_key(|l| l.entity);
        Ok(out)
    }

    /// Notes what an item has among its values and notes.
    fn told(&mut self, item: &PmiItem, used: &mut BTreeSet<u64>, values: &mut BTreeSet<u64>) -> Result<(), PmiError> {
        let count = item.values.len().saturating_add(item.notes.len());
        self.meter.step(len64(count))?;
        self.meter.charge(INDEX_COST.saturating_mul(2).saturating_mul(len64(count)))?;
        values.extend(item.values.iter().map(|v| v.measure));
        used.extend(item.values.iter().map(|v| v.measure));
        used.extend(item.notes.iter().map(|n| n.entity));
        Ok(())
    }

    /// Links presentations to the PMI items their associations name.
    fn associations(&mut self, items: &mut BTreeMap<u64, PmiItem>) -> Result<(), PmiError> {
        let idx = self.idx;
        let file = self.file;
        for (def, targets) in &idx.assocs {
            let def = *def;
            let def_semantic = idx.classes.get(&def).is_some_and(|c| c.is_characteristic());
            for &p in targets {
                self.meter.step(1)?;
                if !self.defined(p) {
                    if def_semantic {
                        self.add(items, def, Field::Unresolved, p)?;
                    }
                    continue;
                }
                if !idx.is_presentation(p) {
                    continue;
                }
                if !self.defined(def) {
                    self.add(items, p, Field::Unresolved, def)?;
                    continue;
                }
                if !def_semantic {
                    continue;
                }
                self.link(items, p, def)?;
                let Some(pi) = file.data.get(&p) else { continue };
                if !pi.names().any(|n| names::is_callout_name(n.as_str())) {
                    continue;
                }
                let Some(Param::List(members)) = attr(pi, "DRAUGHTING_CALLOUT", 1) else {
                    return Err(malformed(p, "callout_contents"));
                };
                for m in members {
                    self.meter.step(1)?;
                    let Param::Ref(m) = m else { return Err(malformed(p, "callout_contents")) };
                    let m = *m;
                    if !self.defined(m) {
                        self.add(items, p, Field::Unresolved, m)?;
                    } else if idx.is_presentation(m) {
                        self.link(items, m, def)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn link(&mut self, items: &mut BTreeMap<u64, PmiItem>, p: u64, def: u64) -> Result<(), PmiError> {
        self.add(items, p, Field::Refs, def)?;
        self.add(items, def, Field::PresentedBy, p)
    }

    fn add(&mut self, items: &mut BTreeMap<u64, PmiItem>, at: u64, field: Field, n: u64) -> Result<(), PmiError> {
        let Some(item) = items.get_mut(&at) else { return Ok(()) };
        let list = match field {
            Field::Refs => &mut item.refs,
            Field::PresentedBy => &mut item.presented_by,
            Field::Unresolved => &mut item.link_unresolved,
        };
        self.push(list, n)
    }
}

#[derive(Clone, Copy)]
enum Field {
    Refs,
    PresentedBy,
    Unresolved,
}
