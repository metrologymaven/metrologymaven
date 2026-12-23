//! One still through the headless renderer (`VIZ.CAPTURE.SHOT`, `VIZ.CAPTURE.ANIM`): what every
//! capture command stores. Nothing is drawn here; pixels come from `fid_render::headless` and
//! are at most averaged down from a larger render of the same view.
use fid_render::{
    headless::{HeadlessError, ImageManifest, Options, Renderer},
    shade::{
        oit::Quality,
        real::{Hollows, Instead, Look, Progress},
    },
};
use fid_view_state::{
    draw::{opacity, Scene},
    state::ViewState,
};
use std::sync::OnceLock;

/// Smallest and largest side of an image, in pixels.
pub const SIDE_PX: std::ops::RangeInclusive<u32> = 16..=8192;

/// What stands where no geometry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    /// An sRGB colour.
    Solid([u8; 3]),
    Transparent,
}
/// The dark viewport surface of the theme.
pub const THEME: Background = Background::Solid([0x14, 0x1A, 0x21]);

impl Background {
    /// `theme`, `transparent` or `solid:#rrggbb`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "theme" => Some(THEME),
            "transparent" => Some(Self::Transparent),
            _ => {
                let hex = s.strip_prefix("solid:#").filter(|h| h.len() == 6 && h.is_ascii())?;
                if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
                Some(Self::Solid([r, g, b]))
            }
        }
    }
    fn clear(self) -> [f64; 4] {
        match self {
            Self::Solid(c) => {
                let [r, g, b] = c.map(|v| to_linear(f64::from(v) / 255.));
                [r, g, b, 1.]
            }
            Self::Transparent => [0.; 4],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub background: Background,
    /// The render is this many times larger on each side and averaged down in linear light: 1 to 4.
    pub supersample: u32,
    pub look: Look,
    /// Of the realistic look: colours that are darker in hollows, and a shadow under the part.
    pub hollows: Hollows,
    pub contact_shadow: bool,
}

#[derive(Debug)]
pub struct Still {
    pub width: u32,
    pub height: u32,
    /// Rows from the top, 4 bytes per pixel, sRGB, straight alpha.
    pub rgba: Vec<u8>,
    /// What the renderer says of the render the still was made from.
    pub render: ImageManifest,
    /// Of a picture in the realistic look: how much light it has.
    pub light: Option<Progress>,
    /// Whether any pixel shows the scene itself, not only the writing over it.
    pub shows_parts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShotError {
    /// A side is outside [`SIDE_PX`], or the render would not fit the adapter.
    SizeExceedsAdapterLimit,
    BadFormat,
    Render(HeadlessError),
    /// The realistic look was asked for and cannot be drawn. The picture would have the words and the key of a
    /// look that it does not have.
    NotRealistic(Instead),
    Encode(String),
}
impl std::fmt::Display for ShotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SizeExceedsAdapterLimit => f.write_str("SizeExceedsAdapterLimit"),
            Self::BadFormat => f.write_str("BadFormat"),
            Self::Render(e) => write!(f, "Render: {e:?}"),
            Self::NotRealistic(why) => {
                let why = why.as_str().trim_start_matches("Measuring view: ");
                write!(f, "the realistic look cannot draw this: {why}; use the measuring look")
            }
            Self::Encode(e) => write!(f, "Encode: {e}"),
        }
    }
}
impl std::error::Error for ShotError {}

fn to_linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
struct Curves {
    linear: [u32; 256],
    coded: Vec<u8>,
}
/// 16-bit linear light of every sRGB code, and the nearest code of every 16-bit value.
fn curves() -> &'static Curves {
    static CURVES: OnceLock<Curves> = OnceLock::new();
    CURVES.get_or_init(|| {
        let linear: [u32; 256] = std::array::from_fn(|i| (to_linear(i as f64 / 255.) * 65535.).round() as u32);
        let mut coded = Vec::with_capacity(65536);
        let mut code = 0usize;
        for v in 0..=65535u32 {
            while code < 255 && linear[code + 1].abs_diff(v) <= linear[code].abs_diff(v) {
                code += 1;
            }
            coded.push(code as u8);
        }
        Curves { linear, coded }
    })
}

/// Averages `n` by `n` blocks in linear light, weighting colour by alpha.
fn reduce(src: &[[u8; 4]], width: usize, height: usize, n: usize) -> Vec<u8> {
    let c = curves();
    let area = (n * n) as u32;
    let mut out = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u64; 3];
            let mut alpha = 0u32;
            for j in 0..n {
                let row = (y * n + j) * width * n + x * n;
                for p in &src[row..row + n] {
                    alpha += u32::from(p[3]);
                    for (s, &v) in sum.iter_mut().zip(p) {
                        *s += u64::from(c.linear[usize::from(v)]) * u64::from(p[3]);
                    }
                }
            }
            for s in sum {
                let mean = if alpha == 0 { 0 } else { (s + u64::from(alpha) / 2) / u64::from(alpha) };
                out.push(c.coded[mean.min(65535) as usize]);
            }
            out.push(((alpha + area / 2) / area) as u8);
        }
    }
    out
}

/// Renders `scene` as `view` shows it. Its meshes from `over` on are writing over the picture.
pub fn still(
    renderer: &mut Renderer,
    scene: &Scene,
    over: usize,
    view: &ViewState,
    format: Format,
) -> Result<Still, ShotError> {
    if !SIDE_PX.contains(&format.width) || !SIDE_PX.contains(&format.height) {
        return Err(ShotError::SizeExceedsAdapterLimit);
    }
    if !(1..=4).contains(&format.supersample) {
        return Err(ShotError::BadFormat);
    }
    let size = [format.width, format.height].map(|v| v * format.supersample);
    let options = Options {
        quality: Quality::REPORT,
        read_ids: true,
        background: format.background.clear(),
        look: format.look,
        hollows: format.hollows,
        contact_shadow: format.contact_shadow,
        over,
        ..Default::default()
    };
    let image = renderer.render(scene, view, size, options).map_err(|e| match e {
        HeadlessError::SizeExceedsAdapterLimit => ShotError::SizeExceedsAdapterLimit,
        e => ShotError::Render(e),
    })?;
    if let Some(why) = renderer.instead() {
        return Err(ShotError::NotRealistic(why));
    }
    let parts = scene.meshes.get(..over).unwrap_or(&scene.meshes);
    let mut of_parts: Vec<u32> = parts.iter().filter_map(|m| m.triangles.first().map(|t| t.id[0])).collect();
    of_parts.extend(parts.iter().filter_map(|m| m.cap_id));
    of_parts.extend(scene.points.iter().filter_map(|(_, all)| all.first().map(|p| p.id[0])));
    // A click goes through a part that is almost transparent, so it has no ID though it is drawn.
    let faint = |id| (1. / 255.0..0.1).contains(&opacity(view, id));
    let mut all = parts.iter().map(|m| m.entity).chain(scene.points.iter().map(|p| p.0));
    let shows_parts = all.any(faint) || image.ids.iter().any(|id| of_parts.contains(&id[0]));
    let rgba = if format.supersample == 1 {
        image.rgba.concat()
    } else {
        reduce(&image.rgba, format.width as usize, format.height as usize, format.supersample as usize)
    };
    Ok(Still {
        width: format.width,
        height: format.height,
        rgba,
        light: renderer.progress(),
        render: image.manifest,
        shows_parts,
    })
}

/// PNG with fixed settings and no text or time in it: the same pixels give the same bytes.
pub fn png(still: &Still) -> Result<Vec<u8>, ShotError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, still.width, still.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::RelativeColorimetric);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::Up);
    let failed = |e: png::EncodingError| ShotError::Encode(e.to_string());
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(&still.rgba).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(out)
}

/// A PNG without transparency, whose pixels are the same as those of [`png`] on a ground that hides everything behind it.
/// It is made for a document that keeps it, so it is smaller and takes longer. A PDF can take its rows as they are.
pub fn opaque_png(still: &Still) -> Result<Vec<u8>, ShotError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, still.width, still.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::RelativeColorimetric);
    encoder.set_compression(png::Compression::Balanced);
    encoder.set_filter(png::Filter::Adaptive);
    let failed = |e: png::EncodingError| ShotError::Encode(e.to_string());
    let rgb: Vec<u8> = still.rgba.chunks_exact(4).flat_map(|p| p.iter().take(3).copied()).collect();
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(&rgb).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_block_keeps_its_colour_and_an_edge_is_averaged_in_light() {
        for v in 0..=255u8 {
            assert_eq!(reduce(&[[v, 255 - v, v / 2, 255]; 4], 1, 1, 2), [v, 255 - v, v / 2, 255]);
        }
        let (white, black) = ([255; 4], [0, 0, 0, 255]);
        // Half the light of white is sRGB 188.
        assert_eq!(reduce(&[white, black, white, black], 1, 1, 2), [188, 188, 188, 255]);
        // Nothing of an empty sample's colour shows.
        assert_eq!(reduce(&[[200, 10, 10, 255], [0; 4], [0; 4], [0; 4]], 1, 1, 2), [200, 10, 10, 64]);
    }

    #[test]
    fn backgrounds_are_parsed_strictly() {
        assert_eq!(Background::parse("solid:#ff8000"), Some(Background::Solid([255, 128, 0])));
        assert_eq!(Background::parse("theme"), Some(THEME));
        for bad in ["solid:#ff80", "solid:ff8000", "solid:#+f8000", "blue", ""] {
            assert_eq!(Background::parse(bad), None, "{bad}");
        }
    }
}
