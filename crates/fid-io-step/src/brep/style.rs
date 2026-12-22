//! Colours and layers of faces (REQ-IO.CAD.STEP.BREP-005): untrusted metadata.

use std::collections::{BTreeMap, BTreeSet};

use fid_io_reg::UntrustedText;

use super::{BrepBuild, BrepError};
use crate::geom::read::{arg, real, reference, references};
use crate::{P21File, Param};

/// Entities looked at from one styled item: a chain of a few style records, never a graph.
const MAX_STYLE_STEPS: usize = 64;

/// Gives every kept face the colour and layer of its own style, else its shell's, else its
/// body's. A style or layer record this reader cannot follow is ignored: it carries no geometry.
pub(super) fn attach(
    file: &P21File,
    roots: &BTreeMap<u64, Vec<(u64, bool)>>,
    out: &mut BrepBuild,
) -> Result<(), BrepError> {
    let mut colours: BTreeMap<u64, [f64; 3]> = BTreeMap::new();
    let mut layers: BTreeMap<u64, UntrustedText> = BTreeMap::new();
    for (&n, inst) in &file.data {
        for (name, p) in &inst.parts {
            match (name.as_str(), p.as_slice()) {
                ("STYLED_ITEM", [_, Param::List(styles), Param::Ref(item)])
                | ("OVER_RIDING_STYLED_ITEM", [_, Param::List(styles), Param::Ref(item), _]) => {
                    if let Some(c) = colour(file, styles) {
                        colours.insert(*item, c);
                    }
                }
                ("PRESENTATION_LAYER_ASSIGNMENT", [Param::Str(layer), _, items]) if !layer.is_empty() => {
                    for item in references(items, n).unwrap_or_default() {
                        layers.entry(item).or_insert_with(|| layer.to_untrusted());
                    }
                }
                _ => {}
            }
        }
    }
    if colours.is_empty() && layers.is_empty() {
        return Ok(());
    }
    let dropped: BTreeSet<(u64, u64)> = out.omitted.iter().map(|o| (o.body, o.face)).collect();
    for (&body, shells) in roots {
        for &(shell, _) in shells {
            let faces = file.get(shell).and_then(|i| i.parts.first()).map(|(_, p)| p.as_slice()).unwrap_or_default();
            for face in arg(faces, 1, shell).and_then(|l| references(l, shell)).unwrap_or_default() {
                if dropped.contains(&(body, face)) {
                    continue;
                }
                let chain = [face, shell, body];
                let colour = chain.iter().find_map(|n| colours.get(n)).copied();
                let layer = chain.iter().find_map(|n| layers.get(n)).cloned();
                if colour.is_some() || layer.is_some() {
                    out.metadata.insert(face, super::FaceMeta { colour, layer });
                }
            }
        }
    }
    Ok(())
}

/// The first surface colour reached from a list of style assignments.
fn colour(file: &P21File, styles: &[Param]) -> Option<[f64; 3]> {
    let mut stack: Vec<u64> = styles.iter().rev().filter_map(|p| reference(p, 0).ok()).collect();
    for _ in 0..MAX_STYLE_STEPS {
        let n = stack.pop()?;
        for (name, p) in file.get(n).map(|i| i.parts.as_slice()).unwrap_or_default() {
            match name.as_str() {
                "COLOUR_RGB" => {
                    let c = [real(p.get(1)?, n).ok()?, real(p.get(2)?, n).ok()?, real(p.get(3)?, n).ok()?];
                    return c.iter().all(|x| (0.0..=1.0).contains(x)).then_some(c);
                }
                "DRAUGHTING_PRE_DEFINED_COLOUR" => {
                    let Some(Param::Str(name)) = p.first() else { return None };
                    return pre_defined(name.raw());
                }
                // Curve and point styles colour edges, not faces.
                "CURVE_STYLE" | "POINT_STYLE" | "SURFACE_STYLE_BOUNDARY" | "SURFACE_STYLE_SILHOUETTE" => {}
                _ => {
                    for q in p.iter().rev() {
                        match q {
                            Param::Ref(r) => stack.push(*r),
                            Param::List(items) => {
                                stack.extend(items.iter().rev().filter_map(|i| reference(i, n).ok()));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    None
}

/// The eight pre-defined draughting colours by name.
fn pre_defined(name: &str) -> Option<[f64; 3]> {
    Some(match name {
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
