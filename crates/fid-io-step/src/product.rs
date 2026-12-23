//! Products of a STEP file: which part a representation belongs to, and how many placements an
//! assembly has. The first step of `IO.CAD.STEP.ASM`; `IO.CAD.STEP.CMD` uses it to name the part
//! and to say that placements were left out (REQ-007, REQ-008).

use std::collections::{BTreeMap, BTreeSet};

use crate::geom::read::{part, reference};
use crate::{Instance, P21File, Param, StepText};

/// Products by the representations that show them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Products {
    /// The product of each shape representation that belongs to one, by entity number.
    pub of_representation: BTreeMap<u64, u64>,
    /// Name of each product (its ID when it has no name), untrusted.
    pub names: BTreeMap<u64, StepText>,
    /// Products that no other one contains, by entity number.
    pub tops: Vec<u64>,
    /// Uses of one product in another (`next_assembly_usage_occurrence`).
    pub placements: u64,
    /// Representations placed in another one (`mapped_item`).
    pub mapped: u64,
}

fn of<'a>(inst: &'a Instance, name: &str) -> Option<&'a [Param]> {
    part(inst, name).ok().flatten()
}

fn at(p: &[Param], i: usize) -> Option<u64> {
    p.get(i).and_then(|p| reference(p, 0).ok())
}

/// The first of `names` that `inst` has, with its parameters.
fn any<'a>(inst: &'a Instance, names: &[&str]) -> Option<&'a [Param]> {
    names.iter().find_map(|n| of(inst, n))
}

/// The product that a `property_definition` or its subtype `definition` describes.
fn product_of(file: &P21File, definition: u64) -> Option<u64> {
    let shape = file.get(definition)?;
    // product_definition_shape(name, description, definition).
    defined(file, at(any(shape, &["PRODUCT_DEFINITION_SHAPE", "PROPERTY_DEFINITION"])?, 2)?)
}

/// The product of a `product_definition`.
fn defined(file: &P21File, used: u64) -> Option<u64> {
    // product_definition(id, description, formation, frame of reference).
    let formation =
        at(any(file.get(used)?, &["PRODUCT_DEFINITION", "PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS"])?, 2)?;
    // product_definition_formation(id, description, of product).
    let names = ["PRODUCT_DEFINITION_FORMATION", "PRODUCT_DEFINITION_FORMATION_WITH_SPECIFIED_SOURCE"];
    let product = at(any(file.get(formation)?, &names)?, 2)?;
    of(file.get(product)?, "PRODUCT").map(|_| product)
}

/// Reads the products of `file`. Anything malformed is left out: a part without a product is a
/// part without a name.
pub fn products(file: &P21File) -> Products {
    let mut out = Products::default();
    // Representations that show the same shape (`shape_representation_relationship` between the
    // one that has the product and the one that has the solid).
    let mut same: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    let mut contained: BTreeSet<u64> = BTreeSet::new();
    for (&n, inst) in &file.data {
        if let Some(p) = any(inst, &["SHAPE_DEFINITION_REPRESENTATION"]) {
            if let (Some(definition), Some(representation)) = (at(p, 0), at(p, 1)) {
                if let Some(product) = product_of(file, definition) {
                    out.of_representation.entry(representation).or_insert(product);
                }
            }
        }
        if let Some([id, name, ..]) = of(inst, "PRODUCT") {
            let text = [name, id].into_iter().find_map(|p| match p {
                Param::Str(s) if !s.is_empty() => Some(s.clone()),
                _ => None,
            });
            out.names.insert(n, text.unwrap_or_default());
        }
        // next_assembly_usage_occurrence(id, name, description, whole, part, designator).
        if let Some(p) = of(inst, "NEXT_ASSEMBLY_USAGE_OCCURRENCE") {
            out.placements += 1;
            contained.extend(at(p, 4).and_then(|used| defined(file, used)));
        }
        if of(inst, "MAPPED_ITEM").is_some() {
            out.mapped += 1;
        }
        // One with a transformation places a part and says nothing about its shape.
        if of(inst, "REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION").is_none() {
            let relation = any(inst, &["SHAPE_REPRESENTATION_RELATIONSHIP"])
                .filter(|p| p.len() >= 4)
                .or_else(|| of(inst, "REPRESENTATION_RELATIONSHIP"));
            if let Some((a, b)) = relation.and_then(|p| Some((at(p, 2)?, at(p, 3)?))) {
                same.entry(a).or_default().insert(b);
                same.entry(b).or_default().insert(a);
            }
        }
    }
    out.tops = out.names.keys().copied().filter(|p| !contained.contains(p)).collect();
    // The product goes over to every representation related to one that has it.
    let mut next: Vec<(u64, u64)> = out.of_representation.iter().map(|(&r, &p)| (r, p)).collect();
    while let Some((r, product)) = next.pop() {
        for &other in same.get(&r).into_iter().flatten() {
            if let std::collections::btree_map::Entry::Vacant(e) = out.of_representation.entry(other) {
                e.insert(product);
                next.push((other, product));
            }
        }
    }
    out
}
