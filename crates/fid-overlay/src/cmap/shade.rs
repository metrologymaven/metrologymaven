//! From values and limits to colours: the one place that decides what a deviation field looks
//! like, for the window, for captures and for reports. It needs no GPU and no window.
//!
//! [`shade_field`] gives every sample a [`Shade`] and the bands of the key. Something that stands
//! for several samples, such as a triangle for its corners, takes [`Shade::worst`], so a picture
//! never hides the sample that a reader must see (D-094). The bins and their counts are the
//! kernel's; the values only order samples and place them on a continuous ramp.
use super::lut::{Error, Lut};
use super::spec::{to_band_set, Catalogue, ColorMapSpec, Mode};
use fid_scan_cmp::band::{Binned, NO_DATA};

/// The two colours of the chequer of samples without data (sRGB).
pub const NO_DATA_COLOURS: [[u8; 3]; 2] = [[0, 0, 0], [0x60, 0x60, 0x60]];
/// Both colours in one, for a mark too small for a pattern.
pub const NO_DATA_POINT: [u8; 3] = [0x30, 0x30, 0x30];
/// The background of every picture that shows a map, in every theme and in captures. It is far from
/// the mark of no data, from the outline and from the band around zero.
pub const MAP_BACKGROUND: [u8; 3] = [0xc8, 0xc8, 0xc8];
/// A body without a map beside one that has a map: a dark grey, the most neutral colour that is in no scale in any
/// kind of vision. A hue would read as a deviation.
pub const NEIGHBOUR_COLOUR: [u8; 3] = [0x56, 0x50, 0x4a];

/// How a colour is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    Plain,
    /// Strictly beyond the range of a continuous map: hatched.
    Beyond,
    /// Chequered in [`NO_DATA_COLOURS`].
    NoData,
    /// Outside the tolerance limits: the colour of the band under crossed lines. It says where the
    /// value lies and is no verdict on the part.
    Outside,
}

/// Why a sample must be seen, from the least to the most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Within the scale, and within the limits as far as they are known.
    Within,
    NoData,
    /// Strictly beyond the first or the last edge of the scale.
    Beyond,
    /// Outside the tolerance limits.
    OutsideLimits,
}

/// The look of one sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shade {
    /// sRGB. For [`Pattern::NoData`] the first colour of the chequer.
    pub colour: [u8; 3],
    pub pattern: Pattern,
    pub class: Class,
    /// Distance from nominal in metres, zero without data.
    pub distance: f64,
    /// Beyond the range of a continuous map, whose end colour alone would look like a value within it.
    pub clamped: bool,
}
impl Shade {
    /// The sample that stands for several: the highest class, and within it the largest distance.
    /// Two that are equally far on both sides of nominal are told apart by their colour, so the order
    /// of the samples never counts.
    pub fn worst(samples: impl IntoIterator<Item = Self>) -> Option<Self> {
        samples
            .into_iter()
            .max_by(|a, b| a.class.cmp(&b.class).then(a.distance.total_cmp(&b.distance)).then(a.colour.cmp(&b.colour)))
    }
}

/// The tolerance limits of a deviation in metres, as far as they are known.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Limits {
    pub lower: Option<f64>,
    pub upper: Option<f64>,
}
impl Limits {
    /// Whether there is any limit.
    pub fn are_known(self) -> bool {
        self.lower.is_some() || self.upper.is_some()
    }
    fn exclude(self, v: f64) -> bool {
        self.lower.is_some_and(|l| v < l) || self.upper.is_some_and(|u| v > u)
    }
}

/// One line of the key, in metres. A kernel bin holds its upper edge and not its lower one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyBand {
    pub colour: [u8; 3],
    pub from: Option<f64>,
    pub to: Option<f64>,
    /// None for a mark on a continuous ramp.
    pub count: Option<u64>,
    pub pattern: Pattern,
}

/// A deviation field in the colours of its map.
#[derive(Debug, Clone, PartialEq)]
pub struct Shading {
    /// One for each sample of the field, in its order.
    pub samples: Vec<Shade>,
    /// The key, from the lowest to the highest.
    pub key: Vec<KeyBand>,
    pub no_data: u64,
    /// The limits that were applied. A key says so when there are none.
    pub limits: Limits,
}

/// Colours a field. `binned` is the kernel's result for the field and the edges of `spec`, and
/// `values` are the deviations in metres that it was made from.
pub fn shade_field(
    spec: &ColorMapSpec,
    catalogue: &Catalogue,
    binned: &Binned,
    values: &[f64],
    limits: Limits,
) -> Result<Shading, Error> {
    let bands = to_band_set(spec).map_err(|_| Error::InvalidField)?;
    if binned.band_set_digest != bands.digest() {
        return Err(Error::Stale);
    }
    let edges = bands.boundaries();
    let (Some(&low), Some(&high)) = (edges.first(), edges.last()) else { return Err(Error::InvalidField) };
    let known = [limits.lower, limits.upper];
    if known.iter().flatten().any(|l| !l.is_finite())
        || values.len() != binned.bins.len()
        || limits.lower.zip(limits.upper).is_some_and(|(l, u)| l > u)
    {
        return Err(Error::InvalidField);
    }
    // The table is the palette, then the two colours beyond it, then the neutral one.
    let lut = Lut::new(spec, catalogue, binned.field_digest)?;
    let palette: Vec<[u8; 3]> = lut.swatches().iter().map(|c| [c[0], c[1], c[2]]).collect();
    let palette = palette.get(..palette.len().saturating_sub(3)).unwrap_or_default();
    let stepped = spec.input().mode == Mode::Stepped;
    let on_ramp = |v: f64| {
        let t = if high > low { ((v - low) / (high - low)).clamp(0., 1.) } else { 0.5 };
        palette.get((t * palette.len().saturating_sub(1) as f64).round() as usize).copied()
    };
    let (mut below, mut above) = (0_u64, 0_u64);
    let mut samples = Vec::with_capacity(values.len());
    for (&bin, &v) in binned.bins.iter().zip(values) {
        if bin == NO_DATA {
            let colour = NO_DATA_COLOURS[0];
            samples.push(Shade {
                colour,
                pattern: Pattern::NoData,
                class: Class::NoData,
                distance: 0.,
                clamped: false,
            });
            continue;
        }
        if !v.is_finite() {
            return Err(Error::InvalidField);
        }
        let beyond = v < low || v > high;
        below += u64::from(v < low);
        above += u64::from(v > high);
        let colour = if stepped { palette.get(usize::from(bin)).copied() } else { on_ramp(v) };
        let class = match (limits.exclude(v), beyond) {
            (true, _) => Class::OutsideLimits,
            (_, true) => Class::Beyond,
            _ => Class::Within,
        };
        samples.push(Shade {
            colour: colour.ok_or(Error::InvalidField)?,
            pattern: match class {
                Class::OutsideLimits => Pattern::Outside,
                // The outer bands of a stepped map have colours of their own.
                _ if beyond && !stepped => Pattern::Beyond,
                _ => Pattern::Plain,
            },
            class,
            distance: v.abs(),
            clamped: beyond && !stepped,
        });
    }
    let mut key = Vec::new();
    if stepped {
        for (i, (&colour, band)) in palette.iter().zip(&binned.summary).enumerate() {
            let from = i.checked_sub(1).and_then(|k| edges.get(k)).copied();
            let to = edges.get(i).copied();
            key.push(KeyBand { colour, from, to, count: Some(band.count), pattern: Pattern::Plain });
        }
    } else {
        let mark = |at: f64| {
            let colour = on_ramp(at).ok_or(Error::InvalidPalette)?;
            Ok(KeyBand { colour, from: Some(at), to: Some(at), count: None, pattern: Pattern::Plain })
        };
        let end =
            |at, from, to, count| Ok(KeyBand { from, to, count: Some(count), pattern: Pattern::Beyond, ..mark(at)? });
        key.push(end(low, None, Some(low), below)?);
        for step in 0..=4_u32 {
            key.push(mark(low + (high - low) * (f64::from(step) / 4.))?);
        }
        key.push(end(high, Some(high), None, above)?);
    }
    Ok(Shading { samples, key, no_data: binned.no_data_count, limits })
}
