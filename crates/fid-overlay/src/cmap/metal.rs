//! Which part of a comparison the realistic look draws as metal (D-135, VIZ.RENDER.SHADE.REAL.PICT): what lies
//! within the limits, or without limits within the middle band of the key. It says where a value lies and judges
//! nothing.
use super::shade::{Limits, Pattern, Shading};
use crate::legend::linear;
use fid_uuid::Uuid;
use fid_view_state::draw::{Paint, Rgb, Scene};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Metal {
    /// What lies within these tolerance limits, which the picture marks.
    Limits(Limits),
    /// The band of the key with zero inside, by its colour.
    Band([u8; 3]),
    /// No band has zero inside, so nothing is metal.
    Nothing,
}
impl Metal {
    pub fn of(shading: &Shading) -> Self {
        if shading.limits.are_known() {
            return Self::Limits(shading.limits);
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
            Self::Limits(l) => {
                l.lower.is_none_or(|x| from.is_some_and(|f| f >= x))
                    && l.upper.is_none_or(|x| to.is_some_and(|t| t <= x))
            }
            Self::Band(c) => c == colour,
            Self::Nothing => false,
        }
    }
    /// Whether a triangle that is drawn so lies within. It has the colour of its worst corner, so all of them do.
    fn takes(self, paint: Paint, colour: Rgb) -> bool {
        match self {
            Self::Limits(_) => matches!(paint, Paint::Flat | Paint::Hatched),
            Self::Band(c) => paint == Paint::Flat && is_same(colour, c),
            Self::Nothing => false,
        }
    }
}

/// Whether a linear colour is that of an sRGB code: nearer to it than to the codes beside it. Colours come here
/// from conversions that differ in the last digits.
fn is_same(colour: Rgb, code: [u8; 3]) -> bool {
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
                Some(m) if m.takes(t.paint, t.colour) => Paint::Lit,
                None if t.paint == Paint::Lit => Paint::Flat,
                _ => t.paint,
            };
        }
    }
}
