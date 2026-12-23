//! Which part of a comparison the realistic look draws as metal (D-135, VIZ.RENDER.SHADE.REAL.PICT): what lies
//! within the limits, or without limits within the middle band of the key. It says where a value lies and judges
//! nothing.
use super::shade::{KeyBand, Limits, Pattern, Shading};
use crate::legend::linear;
use fid_uuid::Uuid;
use fid_view_state::draw::{Paint, Rgb, Scene};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Metal {
    /// What lies within these tolerance limits and within the scale. A triangle shows its worst corner, and a value
    /// beyond the scale comes before a corner without any, so what has one of the colours beyond the scale could
    /// have a corner that was not judged.
    Limits(Limits, [Option<[u8; 3]>; 2]),
    /// The band of the key with zero inside, by its colour.
    Band([u8; 3]),
    /// No band has zero inside, so nothing is metal.
    Nothing,
}
impl Metal {
    /// `surface` when the element has triangles: points are never metal.
    pub fn of(shading: &Shading, surface: bool) -> Self {
        if !surface {
            return Self::Nothing;
        }
        if shading.limits.are_known() {
            let open = |b: Option<&KeyBand>| b.filter(|b| b.pattern == Pattern::Plain).map(|b| b.colour);
            return Self::Limits(shading.limits, [open(shading.key.first()), open(shading.key.last())]);
        }
        let has_zero = |a: Option<f64>, b: Option<f64>| a.is_some_and(|a| a < 0.) && b.is_some_and(|b| b > 0.);
        let mut same = shading.key.iter().filter(|b| b.pattern == Pattern::Plain && has_zero(b.from, b.to));
        match same.next() {
            // The colour stands for the band, so no other band may have it.
            Some(band) if shading.key.iter().filter(|b| b.colour == band.colour).count() == 1 => {
                Self::Band(band.colour)
            }
            _ => Self::Nothing,
        }
    }
    /// Whether all of a band of the key is metal, so that its colour is nowhere on the part.
    pub fn has_band(self, colour: [u8; 3], [from, to]: [Option<f64>; 2]) -> bool {
        match self {
            Self::Limits(_, ends) if from.is_none() || to.is_none() || ends.contains(&Some(colour)) => false,
            Self::Limits(l, _) => {
                l.lower.is_none_or(|x| from.is_some_and(|f| f >= x))
                    && l.upper.is_none_or(|x| to.is_some_and(|t| t <= x))
            }
            Self::Band(c) => c == colour,
            Self::Nothing => false,
        }
    }
    /// Whether a limit lies beyond the scale or is not given, so that not all that is within the limits is metal.
    pub fn ends_with_scale(self, edges: &[[Option<f64>; 2]]) -> bool {
        let Self::Limits(l, _) = self else { return false };
        let ends = |pick: fn(f64, f64) -> f64| edges.iter().flatten().flatten().copied().reduce(pick);
        let (low, high) = (ends(f64::min), ends(f64::max));
        l.lower.is_none_or(|x| low.is_some_and(|e| x < e)) || l.upper.is_none_or(|x| high.is_some_and(|e| x > e))
    }
    /// Whether a triangle that is drawn so lies within with all its corners.
    fn takes(self, paint: Paint, colour: Rgb) -> bool {
        match self {
            Self::Limits(_, ends) => paint == Paint::Flat && !ends.iter().flatten().any(|c| is_same(colour, *c)),
            Self::Band(c) => paint == Paint::Flat && is_same(colour, c),
            Self::Nothing => false,
        }
    }
}

/// Whether a linear colour is that of an sRGB code: nearer to it than to the codes beside it. Colours come here
/// from conversions that differ in the last digits.
pub(super) fn is_same(colour: Rgb, code: [u8; 3]) -> bool {
    let near = |(i, x): (usize, f32)| {
        let beside = |d: i16| {
            let mut c = code;
            c[i] = u8::try_from(i16::from(c[i]) + d).ok()?;
            Some((linear(c)[i] - x).abs())
        };
        let own = beside(0).unwrap_or(f32::MAX);
        [-1, 1].into_iter().filter_map(beside).all(|other| own < other)
    };
    colour.into_iter().enumerate().all(near)
}

/// Makes a scene ready for the realistic look. `maps` has the coloured elements that are shown, each with what of
/// it is metal, or nothing for all colours. Beside a coloured element nothing else is metal.
pub fn dress(scene: &mut Scene, maps: &BTreeMap<Uuid, Metal>) {
    if maps.is_empty() {
        return;
    }
    for mesh in &mut scene.meshes {
        let metal = maps.get(&mesh.entity).copied();
        for t in &mut mesh.triangles {
            t.paint = match metal {
                Some(m) if m.takes(t.paint, t.colour) => Paint::Metal,
                None if t.paint == Paint::Lit => Paint::Flat,
                _ => t.paint,
            };
        }
    }
}
