//! Colour-map display streams. The kernel alone supplies classifications.
//! The renderer uploads these bytes to the sRGB texture on the point pass.
use super::spec::{to_band_set, Catalogue, ColorMapSpec, Mode};
use fid_render::lod::{
    attr::{Attributes, Material},
    raster::Chunk,
};
use fid_scan_cmp::band::{Binned, EDGE_LIMITED, NO_DATA};
use fid_types::Digest;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPalette,
    Stale,
    InvalidField,
    InvalidPoint,
    WrongMode,
}
type Result<T> = std::result::Result<T, Error>;
type Rgba = [u8; 4];

fn decode(s: &str) -> Result<Rgba> {
    let n = s
        .strip_prefix('#')
        .filter(|v| v.len() == 6 && v.bytes().all(|x| x.is_ascii_hexdigit()))
        .ok_or(Error::InvalidPalette)?;
    let bits = u32::from_str_radix(n, 16).map_err(|_| Error::InvalidPalette)?;
    let [_, r, g, b] = bits.to_be_bytes();
    Ok([r, g, b, 255])
}

/// One LUT and a verified binding to one specific field and set of bands.
/// The last entry is the colour of points without data, which no palette has (D-094).
pub struct Lut {
    palette: Vec<Rgba>,
    count: u16,
    mode: Mode,
    bands: Digest,
    field: Digest,
    edges: Vec<f64>,
}
impl Lut {
    pub fn new(spec: &ColorMapSpec, catalogue: &Catalogue, field: Digest) -> Result<Self> {
        let input = spec.input();
        let bands = to_band_set(spec).map_err(|_| Error::InvalidField)?;
        let swatches = catalogue.colours(&input.palette).ok_or(Error::InvalidPalette)?;
        let mut palette = swatches.iter().map(|s| decode(s)).collect::<Result<Vec<_>>>()?;
        if !(2..=65532).contains(&palette.len())
            || (input.mode == Mode::Stepped && palette.len() != bands.boundaries().len() + 1)
        {
            return Err(Error::InvalidPalette);
        }
        let [r, g, b] = super::shade::NO_DATA_POINT;
        let count = palette.len() as u16;
        let first = *palette.first().ok_or(Error::InvalidPalette)?;
        let last = *palette.last().ok_or(Error::InvalidPalette)?;
        palette.extend([first, last, [r, g, b, 255]]);
        Ok(Self { palette, count, mode: input.mode, bands: bands.digest(), field, edges: bands.boundaries().to_vec() })
    }
    pub fn swatches(&self) -> &[Rgba] {
        &self.palette
    }
    /// `value` is the sample on a continuous map. The kernel's outer bins hold the edge itself, and a
    /// value at an edge is not beyond the range (D-094).
    fn encode(&self, bin: u16, value: Option<f64>) -> Result<Attributes> {
        let at_edge = |edge: Option<&f64>| value.is_some() && value == edge.copied();
        let mut hatch = false;
        let index = if bin == NO_DATA {
            self.count + 2
        } else if bin == EDGE_LIMITED {
            // Neutral like a point without a value, but hatched: it has one that is no wall thickness.
            hatch = true;
            self.count + 2
        } else if usize::from(bin) > self.edges.len() {
            return Err(Error::InvalidField);
        } else if self.mode == Mode::Stepped {
            bin
        } else if bin == 0 && !at_edge(self.edges.first()) {
            hatch = true;
            self.count
        } else if usize::from(bin) == self.edges.len() && !at_edge(self.edges.last()) {
            hatch = true;
            self.count + 1
        }
        // Continuous interior bins use a single data marker. The variation
        // within this class is deliberately display-only.
        else {
            0
        };
        Ok(Attributes { bin: Some(index), hatch, ..Attributes::default() })
    }
    fn pack(&self, binned: &Binned, positions: &[[f64; 3]], values: Option<&[f64]>) -> Result<Chunk> {
        if binned.band_set_digest != self.bands || binned.field_digest != self.field {
            return Err(Error::Stale);
        }
        let attrs = {
            let value = |i: usize| values.and_then(|v| v.get(i)).copied();
            let encoded = binned.bins.iter().enumerate().map(|(i, &bin)| self.encode(bin, value(i)));
            encoded.collect::<Result<Vec<_>>>()?
        };
        Chunk::pack(positions, None, &attrs).map_err(|_| Error::InvalidPoint)
    }
    /// Stepped draws have no scalar argument or buffer.
    pub fn stepped(&self, binned: &Binned, positions: &[[f64; 3]]) -> Result<(Chunk, Material)> {
        if self.mode != Mode::Stepped {
            return Err(Error::WrongMode);
        }
        Ok((self.pack(binned, positions, None)?, Material::Stepped(self.palette.clone())))
    }
    pub fn continuous(&self, binned: &Binned, positions: &[[f64; 3]], values: &[f64]) -> Result<(Chunk, Material)> {
        if self.mode != Mode::Continuous {
            return Err(Error::WrongMode);
        }
        let chunk = self.pack(binned, positions, Some(values))?;
        let low = *self.edges.first().ok_or(Error::InvalidField)? as f32;
        let high = *self.edges.last().ok_or(Error::InvalidField)? as f32;
        if !low.is_finite() || !high.is_finite() || low >= high || values.len() != positions.len() {
            return Err(Error::InvalidField);
        }
        let values = values
            .iter()
            .zip(&binned.bins)
            .map(|(&v, &bin)| {
                let x = v as f32;
                if bin == NO_DATA || bin == EDGE_LIMITED {
                    Ok(0.)
                } else if x.is_finite() {
                    Ok(x)
                } else {
                    Err(Error::InvalidField)
                }
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((chunk, Material::Continuous { palette: self.palette.clone(), range: [low, high], values }))
    }
}
