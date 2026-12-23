//! On which side of nominal a value lies, for a grey print and for those who cannot tell the colours apart: what has a
//! band below nominal is under level lines. The colours stay as they are, and nothing is judged.
use super::{
    metal::is_same,
    shade::{KeyBand, Pattern, Shading},
};
use fid_uuid::Uuid;
use fid_view_state::draw::{Paint, Scene};
use std::collections::{BTreeMap, BTreeSet};

/// What the key says about the lines...
pub const LINES: &str = "Level lines: bands below nominal";
/// ...when a band ends at nominal, which it holds...
pub const LINES_TO_NOMINAL: &str = "Level lines: bands up to nominal";
/// ...when the scale has no such band...
pub const NOTHING: &str = "No band below nominal, so no level lines";
/// ...and about points, which are too small for lines.
pub const POINTS: &str = "Points below nominal cannot be told apart in a grey print";

/// Whether all of a band lies below nominal, or ends there.
pub fn is_below(band: &KeyBand) -> bool {
    band.to.is_some_and(|to| to <= 0.)
}

/// Why the lines cannot be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unmarked {
    /// A continuous map has no bands, only samples of its colours.
    NoBands,
    /// A colour stands on both sides of nominal, so no band can be known by it.
    SameColour,
}
impl std::fmt::Display for Unmarked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoBands => "mark_below_nominal needs a colour map with bands; this one is continuous",
            Self::SameColour => "the colour map has the same colour above and below nominal",
        })
    }
}

/// The bands of one element that lie below nominal.
#[derive(Debug, Clone, PartialEq)]
pub struct Below {
    colours: Vec<[u8; 3]>,
    to_nominal: bool,
    surface: bool,
}
impl Below {
    /// `surface` when the element has triangles.
    pub fn of(shading: &Shading, surface: bool) -> Result<Self, Unmarked> {
        if shading.key.iter().any(|b| b.count.is_none() || b.pattern != Pattern::Plain) {
            return Err(Unmarked::NoBands);
        }
        let (below, rest): (Vec<&KeyBand>, Vec<&KeyBand>) = shading.key.iter().partition(|b| is_below(b));
        let colours: Vec<_> = below.iter().map(|b| b.colour).collect();
        if rest.iter().any(|b| colours.contains(&b.colour)) {
            return Err(Unmarked::SameColour);
        }
        Ok(Self { colours, to_nominal: below.iter().any(|b| b.to == Some(0.)), surface })
    }
    /// Whether the band of this colour is under lines.
    pub fn has(&self, colour: [u8; 3]) -> bool {
        self.surface && self.colours.contains(&colour)
    }
}

/// What a picture of these elements has to say, each line once.
pub fn words<'a>(all: impl IntoIterator<Item = &'a Below>) -> Vec<String> {
    let line = |b: &Below| match (b.surface, b.colours.is_empty(), b.to_nominal) {
        (_, true, _) => NOTHING,
        (false, ..) => POINTS,
        (true, _, true) => LINES_TO_NOMINAL,
        (true, _, false) => LINES,
    };
    let mut said: BTreeSet<_> = all.into_iter().map(line).collect();
    // Beside an element with lines it would contradict them.
    if said.len() > 1 {
        said.remove(NOTHING);
    }
    said.into_iter().map(str::to_owned).collect()
}

/// Puts the lines on every triangle that has the colour of one of these bands.
pub fn dress(scene: &mut Scene, maps: &BTreeMap<Uuid, Below>) {
    for mesh in &mut scene.meshes {
        let Some(below) = maps.get(&mesh.entity) else { continue };
        for t in &mut mesh.triangles {
            t.paint = match t.paint {
                Paint::Flat if below.colours.iter().any(|c| is_same(t.colour, *c)) => Paint::Below,
                Paint::Outside if below.colours.iter().any(|c| is_same(t.colour, *c)) => Paint::OutsideBelow,
                other => other,
            };
        }
    }
}
