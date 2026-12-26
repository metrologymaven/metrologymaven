//! Colour-map display streams. The kernel alone supplies classifications.
//! The renderer uploads these bytes to the sRGB texture on the point pass.
use super::spec::{to_band_set, Catalogue, ColorMapSpec, Mode, Palette};
use fid_render::lod::{
    attr::{Attributes, Material},
    raster::Chunk,
};
use fid_scan_cmp::band::{Binned, NO_DATA};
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
/// Palette catalogue v1 has a neutral centre but no separate no-data token.
/// Use the CVD centre consistently for all ramps, including sequential ones.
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
        let cvd = catalogue.colours(&Palette { id: "pal.step.cvd".into(), version: 1 }).ok_or(Error::InvalidPalette)?;
        let neutral = decode(cvd.get(cvd.len() / 2).ok_or(Error::InvalidPalette)?)?;
        let count = palette.len() as u16;
        let first = *palette.first().ok_or(Error::InvalidPalette)?;
        let last = *palette.last().ok_or(Error::InvalidPalette)?;
        palette.extend([first, last, neutral]);
        Ok(Self { palette, count, mode: input.mode, bands: bands.digest(), field, edges: bands.boundaries().to_vec() })
    }
    pub fn swatches(&self) -> &[Rgba] {
        &self.palette
    }
    fn pack(&self, binned: &Binned, positions: &[[f64; 3]]) -> Result<Chunk> {
        if binned.band_set_digest != self.bands || binned.field_digest != self.field {
            return Err(Error::Stale);
        }
        let edge_len = self.edges.len();
        let is_stepped = self.mode == Mode::Stepped;
        let count = self.count;
        let mut attrs = Vec::with_capacity(binned.bins.len());
        for &bin in &binned.bins {
            let mut hatch = false;
            let index = if bin == NO_DATA {
                count + 2
            } else if usize::from(bin) > edge_len {
                return Err(Error::InvalidField);
            } else if is_stepped {
                bin
            } else if bin == 0 {
                hatch = true;
                count
            } else if usize::from(bin) == edge_len {
                hatch = true;
                count + 1
            } else {
                // Continuous interior bins use a single data marker. The variation
                // within this class is deliberately display-only.
                0
            };
            attrs.push(Attributes { bin: Some(index), hatch, ..Attributes::default() });
        }
        Chunk::pack(positions, None, &attrs).map_err(|_| Error::InvalidPoint)
    }
    /// Stepped draws have no scalar argument or buffer.
    pub fn stepped(&self, binned: &Binned, positions: &[[f64; 3]]) -> Result<(Chunk, Material)> {
        if self.mode != Mode::Stepped {
            return Err(Error::WrongMode);
        }
        Ok((self.pack(binned, positions)?, Material::Stepped(self.palette.clone())))
    }
    pub fn continuous(&self, binned: &Binned, positions: &[[f64; 3]], values: &[f64]) -> Result<(Chunk, Material)> {
        if self.mode != Mode::Continuous {
            return Err(Error::WrongMode);
        }
        let chunk = self.pack(binned, positions)?;
        let low = *self.edges.first().ok_or(Error::InvalidField)? as f32;
        let high = *self.edges.last().ok_or(Error::InvalidField)? as f32;
        if !low.is_finite() || !high.is_finite() || low >= high || values.len() != positions.len() {
            return Err(Error::InvalidField);
        }
        let mut out = Vec::with_capacity(values.len());
        for (&v, &bin) in values.iter().zip(&binned.bins) {
            let x = v as f32;
            if bin == NO_DATA {
                out.push(0.);
            } else if x.is_finite() {
                out.push(x);
            } else {
                return Err(Error::InvalidField);
            }
        }
        Ok((chunk, Material::Continuous { palette: self.palette.clone(), range: [low, high], values: out }))
    }
}
