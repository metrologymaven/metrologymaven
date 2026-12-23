//! Colours, layers and names of faces, and the count of shape entities that are in no body.

use std::collections::{BTreeMap, BTreeSet};

use super::{is, name_of, of, type_of, FaceMeta};
use crate::geom::read::{real, references};
use crate::{P21File, Param, StepText};

/// Entities looked at from one style on the way to its colour.
const MAX_STYLE_STEPS: usize = 256;

/// Colours and layers by the entity they are given to.
pub(super) struct Looks {
    colours: BTreeMap<u64, [f64; 3]>,
    layers: BTreeMap<u64, StepText>,
}

fn references_in(params: &[Param], out: &mut Vec<u64>) {
    let mut stack: Vec<&Param> = params.iter().rev().collect();
    while let Some(p) = stack.pop() {
        match p {
            Param::Ref(r) => out.push(*r),
            Param::List(l) => stack.extend(l.iter().rev()),
            Param::Typed(_, inner) => stack.push(inner),
            _ => {}
        }
    }
}

/// The colours that a display entity can name by a word instead of numbers.
fn predefined(name: &StepText) -> Option<[f64; 3]> {
    Some(match name.raw() {
        "red" => [1.0, 0.0, 0.0],
        "green" => [0.0, 1.0, 0.0],
        "blue" => [0.0, 0.0, 1.0],
        "yellow" => [1.0, 1.0, 0.0],
        "magenta" => [1.0, 0.0, 1.0],
        "cyan" => [0.0, 1.0, 1.0],
        "black" => [0.0, 0.0, 0.0],
        "white" => [1.0, 1.0, 1.0],
        _ => return None,
    })
}

/// The first surface colour reached from `styles`.
fn colour(file: &P21File, styles: &[Param]) -> Option<[f64; 3]> {
    let mut next = Vec::new();
    references_in(styles, &mut next);
    let mut seen = BTreeSet::new();
    let mut k = 0;
    while let Some(&n) = next.get(k) {
        k += 1;
        if k > MAX_STYLE_STEPS || !seen.insert(n) {
            continue;
        }
        let Some(inst) = file.get(n) else { continue };
        if let Some(p) = of(inst, "COLOUR_RGB") {
            let count = p.len();
            let mut c = [0.0; 3];
            for (i, c) in c.iter_mut().enumerate() {
                *c = real(p.get((count + i).checked_sub(3)?)?, n).ok()?;
            }
            return Some(c);
        }
        if is(inst, "DRAUGHTING_PRE_DEFINED_COLOUR") {
            return predefined(&name_of(inst));
        }
        // The colour of lines is not that of the surface.
        if is(inst, "CURVE_STYLE") || is(inst, "POINT_STYLE") || is(inst, "SURFACE_STYLE_BOUNDARY") {
            continue;
        }
        for (_, p) in &inst.parts {
            references_in(p, &mut next);
        }
    }
    None
}

impl Looks {
    pub(super) fn read(file: &P21File) -> Looks {
        let mut out = Looks { colours: BTreeMap::new(), layers: BTreeMap::new() };
        for (&n, inst) in &file.data {
            // styled_item(name, styles, item); overriding_styled_item adds what it overrides.
            if let [(name, p)] = inst.parts.as_slice() {
                if matches!(name.as_str(), "STYLED_ITEM" | "OVER_RIDING_STYLED_ITEM") {
                    if let [_, styles, Param::Ref(item), ..] = p.as_slice() {
                        if let Some(c) = colour(file, std::slice::from_ref(styles)) {
                            out.colours.insert(*item, c);
                        }
                    }
                }
            }
            if let Some([Param::Str(layer), _, items]) = of(inst, "PRESENTATION_LAYER_ASSIGNMENT") {
                for i in references(items, n).unwrap_or_default() {
                    out.layers.insert(i, layer.clone());
                }
            }
        }
        out
    }

    /// What is known of face `n` of body `body`: its own look, else that of the body.
    pub(super) fn face(&self, file: &P21File, n: u64, body: u64) -> FaceMeta {
        let name = file.get(n).map(name_of).filter(|s| !s.is_empty());
        FaceMeta {
            name,
            colour: self.colours.get(&n).or_else(|| self.colours.get(&body)).copied(),
            layer: self.layers.get(&n).or_else(|| self.layers.get(&body)).cloned(),
        }
    }
}

/// Items of a shape representation that are no shape of their own.
const FRAMES: [&str; 5] =
    ["AXIS2_PLACEMENT_3D", "AXIS1_PLACEMENT", "MAPPED_ITEM", "STYLED_ITEM", "CARTESIAN_TRANSFORMATION_OPERATOR_3D"];
/// The entities bodies are made of.
const BODIES: [&str; 7] = [
    "MANIFOLD_SOLID_BREP",
    "BREP_WITH_VOIDS",
    "FACETED_BREP",
    "SHELL_BASED_SURFACE_MODEL",
    "FACE_BASED_SURFACE_MODEL",
    "CLOSED_SHELL",
    "OPEN_SHELL",
];

/// The items of shape representations and the faces that are in no body, counted by type.
/// `seen` holds the shells and faces of the bodies.
pub(super) fn unused(file: &P21File, seen: &BTreeSet<u64>) -> BTreeMap<String, u64> {
    let mut items: BTreeSet<u64> = BTreeSet::new();
    for (&n, inst) in &file.data {
        if inst.names().any(|n| n.as_str().contains("SHAPE_REPRESENTATION")) {
            for (_, p) in &inst.parts {
                if let [_, list @ Param::List(_), Param::Ref(_)] = p.as_slice() {
                    items.extend(references(list, n).unwrap_or_default());
                }
            }
        }
        if (is(inst, "ADVANCED_FACE") || is(inst, "FACE_SURFACE")) && !seen.contains(&n) {
            items.insert(n);
        }
    }
    let mut out = BTreeMap::new();
    for n in items {
        let Some(inst) = file.get(n) else { continue };
        if FRAMES.iter().chain(&BODIES).any(|b| is(inst, b)) {
            continue;
        }
        *out.entry(type_of(file, n)).or_insert(0) += 1;
    }
    out
}
