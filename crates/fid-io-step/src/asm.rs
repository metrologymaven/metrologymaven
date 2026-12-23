//! STEP products, occurrences and placements (spec node `IO.CAD.STEP.ASM`).
//!
//! [`read_products`] reads the product structure of a parsed file into a [`ProductTree`]: one
//! part per `product_definition`, and one instance per path from a root part to a part, each
//! with its placement. Body coordinates are never touched; a placement is a frame.
//!
//! # Parts
//!
//! A part's representations are those a `shape_definition_representation` gives its
//! `product_definition`, and every representation linked to one of them by a
//! `shape_representation_relationship` without a transformation, unless that one belongs to
//! another part. The part's bodies are the bodies among their items. Three kinds of geometry
//! have no product: a representation placed by a `representation_map` becomes a part of its own,
//! keyed by its entity number; so does any other shape representation with bodies that no
//! product claims; and bodies in no representation, or all bodies of a file with neither
//! products nor mapped items, form the part [`IMPLICIT_PART`].
//!
//! # Occurrences and their placements
//!
//! - A `next_assembly_usage_occurrence` takes its placement from the
//!   `context_dependent_shape_representation` of its shape. An `item_defined_transformation`
//!   between the frames `F1` and `F2` (each in metres, by the unit of the representation it
//!   lies in) says that `F1` in the first representation is where `F2` is in the second. With the
//!   child's representation first the placement is `F2 F1^-1` (first `F1^-1`, then `F2`); some
//!   writers put the parent's first, and then it is `F1 F2^-1`. Which one is the child's is
//!   decided by the representations of the two parts, not by the order.
//! - A `mapped_item` places the mapped representation by `T O^-1`, `O` the map's origin and `T` the
//!   item's target. Where a file gives both for the same parent and child, the mapped items are
//!   the placements of those occurrences that have none of their own, in ascending order, and
//!   are otherwise ignored: they repeat what the occurrences say.
//! - A `cartesian_transformation_operator_3d` maps the child to the parent directly. Its axes must
//!   be orthonormal within 1e-9, right-handed and unscaled.
//!
//! An occurrence whose placement is anything else is skipped with everything below it and
//! listed in [`ProductTree::skipped`].
//!
//! # Instances
//!
//! Every part that no occurrence places is a root: an instance with an empty path and the
//! identity. Below it every occurrence adds its entity number to the path. A root without
//! bodies or occurrences gives no instance.
//!
//! Determinism D0: ascending entity numbers, GEO.FRAME's fixed-order products.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use fid_geo_frame::{Rigid, Transform};
use fid_geo_nurbs::Placement;
use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::geom::place::{axis2_3d, cross, dot, orthonormal, point3, raw_direction, unit};
use crate::geom::read::{arg, get, real, reference};
use crate::geom::{Fail, Units};
use crate::{Instance, P21File, Param, StepHeaderInfo, StepText};

/// The part of bodies without a product: no entity has number 0.
pub const IMPLICIT_PART: u64 = 0;
/// Most occurrences on one path.
pub const MAX_DEPTH: usize = 256;
/// Most instances of one file.
pub const MAX_INSTANCES: usize = 100_000;
/// Largest departure from orthonormal axes in a transformation operator (REQ-003).
pub const ORTHONORMAL_TOL: f64 = 1e-9;

/// The skip cause of REQ-003.
pub const PLACEMENT_UNSUPPORTED: &str = "placement_unsupported";
/// The skip cause of an occurrence without a placement.
pub const PLACEMENT_MISSING: &str = "placement_missing";

/// Why nothing was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsmError {
    /// A product or placement entity has the wrong parameters; `assembly_cycle` when the
    /// occurrence `at` lies on a cycle.
    Malformed { at: u64, what: &'static str },
    /// More than [`MAX_INSTANCES`] instances, [`MAX_DEPTH`] levels or what the budget has.
    LimitExceeded { bound: &'static str },
}

impl AsmError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            AsmError::Malformed { .. } => "malformed",
            AsmError::LimitExceeded { .. } => "limit_exceeded",
        }
    }
}

impl fmt::Display for AsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AsmError::Malformed { at, what } => write!(f, "malformed: #{at}: {what}"),
            AsmError::LimitExceeded { bound } => write!(f, "limit_exceeded: {bound}"),
        }
    }
}

impl std::error::Error for AsmError {}

/// A part definition.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartDef {
    /// The product's name, or its ID when the name is empty; the representation's name for a
    /// part without a product.
    pub name: Option<UntrustedText>,
    /// The product's ID.
    pub id: Option<UntrustedText>,
    /// Entity numbers of its bodies, ascending.
    pub bodies: Vec<u64>,
}

/// One instance of a part.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceRec {
    /// Entity numbers of the occurrences from the root to here; empty for a root.
    pub path: Vec<u64>,
    /// The part, a key of [`ProductTree::parts`].
    pub part: u64,
    /// Part coordinates to the parent's coordinates, metres.
    pub placement: Rigid,
    /// Part coordinates to the root's coordinates, metres.
    pub world: Rigid,
}

/// An occurrence that was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedOccurrence {
    /// The occurrence's or mapped item's entity number.
    pub occurrence: u64,
    /// [`PLACEMENT_UNSUPPORTED`] or [`PLACEMENT_MISSING`].
    pub cause: &'static str,
    /// How many bodies are missing with it, those of the parts below included.
    pub bodies: u64,
}

/// The product structure of a file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProductTree {
    /// Parts by entity number of their `product_definition` (or representation, or
    /// [`IMPLICIT_PART`]).
    pub parts: BTreeMap<u64, PartDef>,
    /// Instances, a parent before its children, siblings by ascending occurrence number.
    pub instances: Vec<InstanceRec>,
    /// The skipped occurrences, ascending.
    pub skipped: Vec<SkippedOccurrence>,
}

impl From<Fail> for AsmError {
    fn from(e: Fail) -> Self {
        match e {
            Fail::Malformed { at, what } => AsmError::Malformed { at, what },
            Fail::Dangling { to } => AsmError::Malformed { at: to, what: "undefined_entity" },
            Fail::Unsupported { at } | Fail::Nurbs { at, .. } | Fail::Geo { at, .. } => {
                AsmError::Malformed { at, what: "unexpected_entity_type" }
            }
            Fail::NonFinite | Fail::DegenerateNormal | Fail::ApproxBudget | Fail::Fit | Fail::BadDomain => {
                AsmError::Malformed { at: 0, what: "geometry" }
            }
        }
    }
}

impl From<IoError> for AsmError {
    fn from(e: IoError) -> Self {
        match e {
            IoError::LimitExceeded { limit, .. } => AsmError::LimitExceeded { bound: limit.as_str() },
            _ => AsmError::LimitExceeded { bound: "budget" },
        }
    }
}

struct Rep<'a> {
    name: &'a Param,
    items: BTreeSet<u64>,
    units: Units,
    shape: bool,
    /// A drawing or a saved view (`draughting_model`). It shows a shape again and places nothing.
    view: bool,
}

/// A relation between two representations, with its transformation if it has one.
#[derive(Clone, Copy)]
struct Relation {
    first: u64,
    second: u64,
    transformation: Option<u64>,
}

struct Mapped {
    item: u64,
    origin: u64,
    child: u64,
    target: u64,
    /// The representation the item lies in.
    parent: u64,
}

/// One edge of the part graph.
struct Occurrence {
    number: u64,
    child: u64,
    placement: Result<Rigid, &'static str>,
}

#[derive(Default)]
struct Tables<'a> {
    reps: BTreeMap<u64, Rep<'a>>,
    /// `product_definition` to its formation.
    definitions: BTreeMap<u64, u64>,
    /// `product_definition_shape` to what it defines.
    shapes: BTreeMap<u64, u64>,
    /// (shape, representation) of every `shape_definition_representation`.
    shape_reps: Vec<(u64, u64)>,
    /// Occurrence: parent and child `product_definition`.
    usages: BTreeMap<u64, (u64, u64)>,
    /// (relation, shape) of every `context_dependent_shape_representation`.
    dependent: Vec<(u64, u64)>,
    relations: BTreeMap<u64, Relation>,
    maps: BTreeMap<u64, (u64, u64)>,
    mapped: Vec<(u64, u64, u64)>,
}

/// Reads the product structure of `file`. `bodies` are the entity numbers of the bodies
/// `IO.CAD.STEP.BREP` built. A few parts that hold each other several times stand for any number of
/// instances, so each instance and its path is charged to `budget` before it is kept.
pub fn read_products(
    file: &P21File,
    header: &StepHeaderInfo,
    bodies: &BTreeSet<u64>,
    budget: &mut Budget,
) -> Result<ProductTree, AsmError> {
    let t = tables(file, header)?;
    let mut tree = ProductTree::default();
    if t.definitions.is_empty() && t.mapped.is_empty() {
        let all = PartDef { bodies: bodies.iter().copied().collect(), ..PartDef::default() };
        tree.parts.insert(IMPLICIT_PART, all);
        return walk(tree, &BTreeMap::new(), budget);
    }

    // The representations of every part.
    let mut links: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for r in t.relations.values().filter(|r| r.transformation.is_none()) {
        links.entry(r.first).or_default().insert(r.second);
        links.entry(r.second).or_default().insert(r.first);
    }
    let mut own: BTreeMap<u64, BTreeSet<u64>> = t.definitions.keys().map(|&d| (d, BTreeSet::new())).collect();
    let mut claimed: BTreeSet<u64> = BTreeSet::new();
    for (shape, rep) in &t.shape_reps {
        if let Some(reps) = t.shapes.get(shape).and_then(|d| own.get_mut(d)) {
            reps.insert(*rep);
            claimed.insert(*rep);
        }
    }
    let mut owner: BTreeMap<u64, u64> = BTreeMap::new();
    for (&part, reps) in &mut own {
        close(reps, &links, &claimed);
        for r in reps.iter() {
            owner.entry(*r).or_insert(part);
        }
    }
    let mapped: BTreeSet<u64> = t.mapped.iter().map(|&(m, _, _)| m).collect();
    // What only a view maps is placed nowhere.
    let shown: BTreeSet<u64> = t.reps.values().filter(|r| !r.view).flat_map(|r| r.items.iter().copied()).collect();
    let maps = t.mapped.iter().filter(|(m, _, _)| shown.contains(m)).filter_map(|(_, map, _)| t.maps.get(map));
    let placed: BTreeSet<u64> = maps.map(|&(_, rep)| rep).collect();
    // The bodies that products have. A representation without a product that holds one of them again, and is
    // placed nowhere, is no second part.
    let of_products: BTreeSet<u64> =
        owner.keys().filter_map(|r| t.reps.get(r)).flat_map(|r| r.items.intersection(bodies)).copied().collect();
    for (&n, rep) in &t.reps {
        let holds = |i: &u64| (bodies.contains(i) && !of_products.contains(i)) || mapped.contains(i);
        if owner.contains_key(&n) || !rep.shape || rep.view || !(placed.contains(&n) || rep.items.iter().any(holds)) {
            continue;
        }
        let mut reps = BTreeSet::from([n]);
        close(&mut reps, &links, &owner.keys().copied().collect());
        for r in &reps {
            owner.insert(*r, n);
        }
        own.insert(n, reps);
    }
    let mut left = bodies.clone();
    for (&part, reps) in &own {
        let mut def = match t.definitions.get(&part) {
            Some(&formation) => product(file, formation),
            None => PartDef { name: t.reps.get(&part).and_then(|r| text(r.name)), ..PartDef::default() },
        };
        let again = !t.definitions.contains_key(&part) && !reps.iter().any(|r| placed.contains(r));
        let inside: BTreeSet<u64> = reps
            .iter()
            .filter_map(|r| t.reps.get(r))
            .flat_map(|r| r.items.intersection(bodies))
            .filter(|b| !(again && of_products.contains(b)))
            .copied()
            .collect();
        left.retain(|b| !inside.contains(b));
        def.bodies = inside.into_iter().collect();
        tree.parts.insert(part, def);
    }
    if !left.is_empty() {
        tree.parts.insert(IMPLICIT_PART, PartDef { bodies: left.into_iter().collect(), ..PartDef::default() });
    }

    let occurrences = occurrences(file, &t, &own, &owner)?;
    for o in occurrences.values().flatten() {
        if let Err(cause) = o.placement {
            tree.skipped.push(SkippedOccurrence { occurrence: o.number, cause, bodies: 0 });
        }
    }
    tree.skipped.sort_by_key(|s| s.occurrence);
    walk(tree, &occurrences, budget)
}

/// Adds every representation reachable over `links` that nothing else claims.
fn close(reps: &mut BTreeSet<u64>, links: &BTreeMap<u64, BTreeSet<u64>>, claimed: &BTreeSet<u64>) {
    let mut stack: Vec<u64> = reps.iter().copied().collect();
    while let Some(r) = stack.pop() {
        for &next in links.get(&r).into_iter().flatten() {
            if !claimed.contains(&next) && reps.insert(next) {
                stack.push(next);
            }
        }
    }
}

fn text(p: &Param) -> Option<UntrustedText> {
    match p {
        Param::Str(s) if !s.is_empty() => Some(StepText::to_untrusted(s)),
        _ => None,
    }
}

/// Name and ID of the product behind a `product_definition_formation`; empty when the chain is
/// broken, since neither carries geometry.
fn product(file: &P21File, formation: u64) -> PartDef {
    let simple = |n: u64| match file.get(n).map(|i| i.parts.as_slice()) {
        Some([(_, p)]) => Some(p.as_slice()),
        _ => None,
    };
    let Some(Param::Ref(product)) = simple(formation).and_then(|p| p.get(2)) else { return PartDef::default() };
    let Some([id, name, ..]) = simple(*product) else { return PartDef::default() };
    PartDef { name: text(name).or_else(|| text(id)), id: text(id), bodies: Vec::new() }
}

/// Collects every entity of the product structure.
fn tables<'a>(file: &'a P21File, header: &StepHeaderInfo) -> Result<Tables<'a>, AsmError> {
    let mut t = Tables::default();
    for (&n, inst) in &file.data {
        for (name, p) in &inst.parts {
            let at = |i: usize| -> Result<u64, Fail> { reference(arg(p, i, n)?, n) };
            match name.as_str() {
                "PRODUCT_DEFINITION" | "PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS" => {
                    t.definitions.insert(n, at(2)?);
                }
                "PRODUCT_DEFINITION_SHAPE" => {
                    t.shapes.insert(n, at(2)?);
                }
                "SHAPE_DEFINITION_REPRESENTATION" => t.shape_reps.push((at(0)?, at(1)?)),
                "NEXT_ASSEMBLY_USAGE_OCCURRENCE" => {
                    t.usages.insert(n, (at(3)?, at(4)?));
                }
                "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION" => t.dependent.push((at(0)?, at(1)?)),
                "REPRESENTATION_MAP" => {
                    t.maps.insert(n, (at(0)?, at(1)?));
                }
                "MAPPED_ITEM" => t.mapped.push((n, at(1)?, at(2)?)),
                _ => {}
            }
            if let [name_param, Param::List(items), Param::Ref(c)] = p.as_slice() {
                if let Some(c) = header.contexts.get(c) {
                    let refs = items.iter().filter_map(|i| if let Param::Ref(r) = i { Some(*r) } else { None });
                    let units = Units { length: c.length_factor_m, angle: 1.0 };
                    let shape = inst.parts.iter().any(|(k, _)| k.as_str().ends_with("SHAPE_REPRESENTATION"));
                    let view = inst.parts.iter().any(|(k, _)| k.as_str() == "DRAUGHTING_MODEL");
                    t.reps.insert(n, Rep { name: name_param, items: refs.collect(), units, shape, view });
                }
            }
        }
        if let Some(r) = relation(inst)? {
            t.relations.insert(n, r);
        }
    }
    for (&n, (parent, child)) in &t.usages {
        if !t.definitions.contains_key(parent) || !t.definitions.contains_key(child) {
            return Err(AsmError::Malformed { at: n, what: "expected_product_definition" });
        }
    }
    Ok(t)
}

/// A representation relationship: its own simple record, or the parts of a complex one.
fn relation(inst: &Instance) -> Result<Option<Relation>, Fail> {
    let n = inst.number;
    let mut ends = None;
    let mut transformation = None;
    for (name, p) in &inst.parts {
        match name.as_str() {
            "SHAPE_REPRESENTATION_RELATIONSHIP" if p.is_empty() => {}
            "REPRESENTATION_RELATIONSHIP" | "SHAPE_REPRESENTATION_RELATIONSHIP" => {
                ends = Some((reference(arg(p, 2, n)?, n)?, reference(arg(p, 3, n)?, n)?));
            }
            "REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION" => {
                transformation = Some(reference(arg(p, p.len().saturating_sub(1), n)?, n)?);
                if let [_, _, first, second, _] = p.as_slice() {
                    ends = Some((reference(first, n)?, reference(second, n)?));
                }
            }
            _ => {}
        }
    }
    Ok(ends.map(|(first, second)| Relation { first, second, transformation }))
}

/// Every occurrence by parent part, ascending.
fn occurrences(
    file: &P21File,
    t: &Tables,
    own: &BTreeMap<u64, BTreeSet<u64>>,
    owner: &BTreeMap<u64, u64>,
) -> Result<BTreeMap<u64, Vec<Occurrence>>, AsmError> {
    let place = Place { file, t };
    let none = BTreeSet::new();
    let mut by_usage: BTreeMap<u64, u64> = BTreeMap::new();
    for (relation, shape) in &t.dependent {
        if let Some(usage) = t.shapes.get(shape).filter(|u| t.usages.contains_key(u)) {
            by_usage.entry(*usage).or_insert(*relation);
        }
    }
    // Mapped items by parent and child part.
    let mut mapped: BTreeMap<(u64, u64), Vec<Mapped>> = BTreeMap::new();
    let mut inside: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let items: BTreeSet<u64> = t.mapped.iter().map(|&(m, _, _)| m).collect();
    for (&r, rep) in t.reps.iter().filter(|(_, rep)| !rep.view) {
        for &item in rep.items.intersection(&items) {
            inside.entry(item).or_default().push(r);
        }
    }
    for &(item, map, target) in &t.mapped {
        let &(origin, rep) = t.maps.get(&map).ok_or(AsmError::Malformed { at: item, what: "expected_map" })?;
        for &parent in inside.get(&item).into_iter().flatten() {
            // A map of something that is no shape (a drawing view, a symbol) places no part.
            if let (Some(&p), Some(&c)) = (owner.get(&parent), owner.get(&rep)) {
                mapped.entry((p, c)).or_default().push(Mapped { item, origin, child: rep, target, parent });
            }
        }
    }
    let mut out: BTreeMap<u64, Vec<Occurrence>> = BTreeMap::new();
    let mut from_usage: BTreeSet<(u64, u64)> = BTreeSet::new();
    let mut taken: BTreeMap<(u64, u64), usize> = BTreeMap::new();
    for (&n, &(parent, child)) in &t.usages {
        from_usage.insert((parent, child));
        let placement = match by_usage.get(&n) {
            Some(relation) => {
                let r = t.relations.get(relation).ok_or(AsmError::Malformed { at: n, what: "expected_relation" })?;
                match r.transformation {
                    // The two representations share their coordinates.
                    None => Ok(Rigid::IDENTITY),
                    Some(op) => {
                        let mine = own.get(&child).unwrap_or(&none);
                        let theirs = own.get(&parent).unwrap_or(&none);
                        let child_second = mine.contains(&r.second) && !mine.contains(&r.first)
                            || theirs.contains(&r.first) && !theirs.contains(&r.second);
                        place.relation(r, op, !child_second)?
                    }
                }
            }
            None => {
                let k = taken.entry((parent, child)).or_default();
                let item = mapped.get(&(parent, child)).and_then(|m| m.get(*k));
                *k += 1;
                item.map_or(Ok(Err(PLACEMENT_MISSING)), |m| place.mapped(m))?
            }
        };
        out.entry(parent).or_default().push(Occurrence { number: n, child, placement });
    }
    for (&(parent, child), items) in &mapped {
        if from_usage.contains(&(parent, child)) {
            continue;
        }
        for m in items {
            let placement = place.mapped(m)?;
            out.entry(parent).or_default().push(Occurrence { number: m.item, child, placement });
        }
    }
    for list in out.values_mut() {
        list.sort_by_key(|o| o.number);
    }
    Ok(out)
}

struct Place<'t, 'a> {
    file: &'a P21File,
    t: &'t Tables<'a>,
}

type Placed = Result<Result<Rigid, &'static str>, AsmError>;

impl Place<'_, '_> {
    fn units(&self, rep: u64) -> Result<Units, AsmError> {
        self.t.reps.get(&rep).map(|r| r.units).ok_or(AsmError::Malformed { at: rep, what: "expected_representation" })
    }

    /// The child's placement from a relation with a transformation.
    fn relation(&self, r: &Relation, op: u64, child_first: bool) -> Placed {
        let inst = get(self.file, op)?;
        let [(name, p)] = inst.parts.as_slice() else { return Ok(Err(PLACEMENT_UNSUPPORTED)) };
        match name.as_str() {
            "ITEM_DEFINED_TRANSFORMATION" => {
                let mut one = reference(arg(p, 2, op)?, op)?;
                let mut two = reference(arg(p, 3, op)?, op)?;
                // Items listed the other way round than their representations.
                let lists = |rep: u64, item: u64| self.t.reps.get(&rep).is_some_and(|x| x.items.contains(&item));
                if lists(r.first, two) && lists(r.second, one) && !(lists(r.first, one) && lists(r.second, two)) {
                    core::mem::swap(&mut one, &mut two);
                }
                let one = self.frame(one, self.units(r.first)?)?;
                let two = self.frame(two, self.units(r.second)?)?;
                let (from, to) = if child_first { (one, two) } else { (two, one) };
                Ok(from.and_then(|f| to.and_then(|t| relative(&f, &t))))
            }
            "CARTESIAN_TRANSFORMATION_OPERATOR_3D" => {
                let into = if child_first { r.second } else { r.first };
                let t = self.operator(op, self.units(into)?)?;
                Ok(if child_first { t } else { t.and_then(|t| relative(&t.into(), &Transform::IDENTITY)) })
            }
            _ => Ok(Err(PLACEMENT_UNSUPPORTED)),
        }
    }

    fn mapped(&self, m: &Mapped) -> Placed {
        let origin = self.frame(m.origin, self.units(m.child)?)?;
        let target = self.frame(m.target, self.units(m.parent)?)?;
        Ok(origin.and_then(|o| target.and_then(|t| relative(&o, &t))))
    }

    /// A placement or a transformation operator as the transform from its own coordinates.
    fn frame(&self, n: u64, units: Units) -> Result<Result<Transform, &'static str>, AsmError> {
        let kind = get(self.file, n)?.parts.first().map(|(k, _)| k.as_str());
        match kind {
            Some("AXIS2_PLACEMENT_3D") => Ok(transform(&axis2_3d(self.file, n, units)?.placement)),
            Some("CARTESIAN_TRANSFORMATION_OPERATOR_3D") => Ok(self.operator(n, units)?.map(Transform::Rigid)),
            _ => Ok(Err(PLACEMENT_UNSUPPORTED)),
        }
    }

    /// A `cartesian_transformation_operator_3d`: its last five parameters are the first and
    /// second axis, the origin, the scale and the third axis [unverified against exporters].
    fn operator(&self, n: u64, units: Units) -> Placed {
        let inst = get(self.file, n)?;
        let p = inst.parts.first().map(|(_, p)| p.as_slice()).unwrap_or_default();
        let Some(tail) = p.len().checked_sub(5).and_then(|k| p.get(k..)) else {
            return Err(AsmError::Malformed { at: n, what: "arity" });
        };
        let [one, two, origin, scale, three] = tail else {
            return Err(AsmError::Malformed { at: n, what: "arity" });
        };
        let axis = |p: &Param| -> Result<Option<[f64; 3]>, Fail> {
            let Param::Ref(d) = p else { return Ok(None) };
            match raw_direction(self.file, *d)?.as_slice() {
                [a, b, c] => unit([*a, *b, *c], *d).map(Some),
                _ => Err(Fail::Malformed { at: *d, what: "dimension" }),
            }
        };
        let x = axis(one)?.unwrap_or([1.0, 0.0, 0.0]);
        let y = axis(two)?.unwrap_or([0.0, 1.0, 0.0]);
        let z = axis(three)?.unwrap_or_else(|| cross(x, y));
        let origin = point3(self.file, reference(origin, n)?, units)?;
        let unscaled = matches!(scale, Param::Unset) || real(scale, n)? == 1.0;
        let square = [dot(x, y), dot(y, z), dot(z, x)].iter().all(|d| d.abs() <= ORTHONORMAL_TOL);
        if !unscaled || !square || dot(cross(x, y), z) <= 0.0 {
            return Ok(Err(PLACEMENT_UNSUPPORTED));
        }
        let (z, x, _) = orthonormal(z, x, n)?;
        let placement = Placement::new(origin, z, x).map_err(|err| Fail::Geo { at: n, err })?;
        Ok(transform(&placement).and_then(rigid_of))
    }
}

/// Frame coordinates to the coordinates the frame is given in.
fn transform(p: &Placement) -> Result<Transform, &'static str> {
    let (x, y, z) = (p.ref_dir(), p.y_dir(), p.axis());
    let r = [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]];
    Rigid::new(r, p.origin()).map(Transform::Rigid).map_err(|_| PLACEMENT_UNSUPPORTED)
}

/// `to from^-1`: first out of `from`, then into `to`.
fn relative(from: &Transform, to: &Transform) -> Result<Rigid, &'static str> {
    let t = from.inverse().and_then(|i| to.compose(&i)).map_err(|_| PLACEMENT_UNSUPPORTED)?;
    rigid_of(t)
}

fn rigid_of(t: Transform) -> Result<Rigid, &'static str> {
    Rigid::new(t.rotation(), t.translation()).map_err(|_| PLACEMENT_UNSUPPORTED)
}

/// Checks the part graph for cycles and lists every instance.
fn walk(
    mut tree: ProductTree,
    occurrences: &BTreeMap<u64, Vec<Occurrence>>,
    budget: &mut Budget,
) -> Result<ProductTree, AsmError> {
    let below = |part: u64| occurrences.get(&part).map(Vec::as_slice).unwrap_or_default();
    // Three colours, over every occurrence whether or not it can be placed.
    let mut done: BTreeSet<u64> = BTreeSet::new();
    // The bodies of each part with all that is below it.
    let mut held: BTreeMap<u64, u64> = BTreeMap::new();
    for &start in tree.parts.keys() {
        let mut open: BTreeSet<u64> = BTreeSet::new();
        let mut stack: Vec<(u64, usize)> = Vec::new();
        if !done.contains(&start) {
            open.insert(start);
            stack.push((start, 0));
        }
        while let Some((part, next)) = stack.last_mut() {
            let part = *part;
            let Some(o) = below(part).get(*next) else {
                open.remove(&part);
                done.insert(part);
                let own = tree.parts.get(&part).map_or(0, |p| p.bodies.len() as u64);
                let all = below(part).iter().filter_map(|o| held.get(&o.child)).fold(own, |a, &b| a.saturating_add(b));
                held.insert(part, all);
                stack.pop();
                continue;
            };
            *next += 1;
            if open.contains(&o.child) {
                return Err(AsmError::Malformed { at: o.number, what: "assembly_cycle" });
            }
            if !done.contains(&o.child) {
                open.insert(o.child);
                stack.push((o.child, 0));
            }
        }
    }
    for o in occurrences.values().flatten() {
        if let Some(s) = tree.skipped.iter_mut().find(|s| s.occurrence == o.number) {
            s.bodies = held.get(&o.child).copied().unwrap_or(0);
        }
    }
    let children: BTreeSet<u64> = occurrences.values().flatten().map(|o| o.child).collect();
    for (&root, def) in &tree.parts {
        if children.contains(&root) || (def.bodies.is_empty() && below(root).is_empty()) {
            continue;
        }
        let first = InstanceRec { path: Vec::new(), part: root, placement: Rigid::IDENTITY, world: Rigid::IDENTITY };
        let mut stack = vec![first];
        while let Some(here) = stack.pop() {
            if here.path.len() >= MAX_DEPTH {
                return Err(AsmError::LimitExceeded { bound: "assembly_depth" });
            }
            for o in below(here.part).iter().rev() {
                let Ok(placement) = o.placement else { continue };
                // Those waiting count too: with `here` they are at least two more.
                if tree.instances.len() + stack.len() + 2 > MAX_INSTANCES {
                    return Err(AsmError::LimitExceeded { bound: "instances" });
                }
                let size = std::mem::size_of::<InstanceRec>() + (here.path.len() + 1) * std::mem::size_of::<u64>();
                budget.charge_elements(1, Position::byte(0))?;
                budget.charge_alloc(size as u64, Position::byte(0))?;
                let world = Transform::Rigid(here.world)
                    .compose(&Transform::Rigid(placement))
                    .map_err(|_| "")
                    .and_then(rigid_of)
                    .map_err(|_| AsmError::Malformed { at: o.number, what: "placement" })?;
                let mut path = Vec::with_capacity(here.path.len() + 1);
                path.extend_from_slice(&here.path);
                path.push(o.number);
                stack.push(InstanceRec { path, part: o.child, placement, world });
            }
            tree.instances.push(here);
        }
    }
    Ok(tree)
}
