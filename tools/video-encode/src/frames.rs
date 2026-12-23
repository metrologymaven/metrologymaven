//! The exported frames of one animation. Every file is checked against the frame manifest, and the
//! manifest is what the journal names, so nothing else can get into the video.
use crate::{file::reduced::Grid, sha256, Result};
use fid_canon::CValue as V;
use std::path::{Path, PathBuf};

pub const FORMAT: &str = "capture-animation@1";
/// Larger than any frame that the software exports (8192 by 8192, four bytes a pixel).
const MAX_FILE: u64 = 300 << 20;
const MAX_FRAMES: usize = 3600;

pub struct Frames {
    pub width: u32,
    pub height: u32,
    /// Digest of the frame manifest.
    pub manifest: String,
    files: Vec<(PathBuf, String)>,
}

pub fn read_file(path: &Path) -> Result<Vec<u8>> {
    let say = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    if std::fs::metadata(path).map_err(|e| say(&e))?.len() > MAX_FILE {
        return Err(say(&"too large"));
    }
    std::fs::read(path).map_err(|e| say(&e))
}

impl Frames {
    /// `manifest` as `fid capture export-media` wrote it: `<first 16 digits>.animation.json`, with
    /// the frames `<first 16 digits>-NNNN.png` beside it or in `folder`.
    pub fn open(manifest: &Path, folder: &Path) -> Result<Self> {
        let bytes = read_file(manifest)?;
        let digest = sha256(&bytes);
        let bad = |what: &str| format!("{}: {what}", manifest.display());
        let Ok(V::Obj(m)) = fid_canon::parse_with_limits(&bytes, bytes.len(), 16) else {
            return Err(bad("not canonical JSON"));
        };
        if m.get("format") != Some(&V::Str(FORMAT.into())) {
            return Err(bad("not a frame manifest"));
        }
        let side = |k: &str| match m.get(k) {
            Some(V::Num(n)) if (16. ..=8192.).contains(n) && n.fract() == 0. => Ok(*n as u32),
            _ => Err(bad(k)),
        };
        let (width, height) = (side("width")?, side("height")?);
        let Some(V::Arr(rows)) = m.get("frames") else { return Err(bad("frames")) };
        if rows.is_empty() || rows.len() > MAX_FRAMES || m.get("frame_count") != Some(&V::Num(rows.len() as f64)) {
            return Err(bad("frame_count"));
        }
        let stem: String = digest.chars().skip("sha256:".len()).take(16).collect();
        let files = rows.iter().enumerate().map(|(i, r)| {
            let V::Obj(r) = r else { return Err(bad("a frame")) };
            let Some(V::Str(image)) = r.get("image") else { return Err(bad("a frame without image")) };
            Ok((folder.join(format!("{stem}-{i:04}.png")), image.clone()))
        });
        Ok(Self { width, height, manifest: digest, files: files.collect::<Result<_>>()? })
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
    /// The digest that the manifest gives for a frame.
    pub fn digest(&self, i: usize) -> Option<&str> {
        self.files.get(i).map(|(_, d)| d.as_str())
    }

    /// The pixels of a frame, after its file has been found to be the one that the manifest names.
    pub fn rgba(&self, i: usize) -> Result<Vec<u8>> {
        let (path, digest) = self.files.get(i).ok_or("no such frame")?;
        let say = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let bytes = read_file(path)?;
        if sha256(&bytes) != *digest {
            return Err(say(&"not the frame that the manifest names"));
        }
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().map_err(|e| say(&e))?;
        let info = reader.info();
        let form = (info.width, info.height, info.color_type, info.bit_depth);
        if form != (self.width, self.height, png::ColorType::Rgba, png::BitDepth::Eight) {
            return Err(say(&"not an 8-bit RGBA picture of the size in the manifest"));
        }
        let mut out = vec![0; reader.output_buffer_size().ok_or_else(|| say(&"too large"))?];
        reader.next_frame(&mut out).map_err(|e| say(&e))?;
        // Transparent pixels have no colour in a video; which one they get would be made up here.
        if out.chunks_exact(4).any(|p| p.last() != Some(&255)) {
            return Err(say(&"has transparent pixels"));
        }
        Ok(out)
    }

    /// The small pictures of all frames, one below the other in one PNG.
    pub fn reference(&self) -> Result<Vec<u8>> {
        let grid =
            Grid::new(self.width as usize, self.height as usize).ok_or("the sides of a frame have to be even")?;
        let mut all = Vec::new();
        for i in 0..self.len() {
            all.extend(grid.reduce(&self.rgba(i)?).ok_or("frame size")?);
        }
        let [columns, rows] = grid.small();
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, columns as u32, (rows * self.len()) as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        let say = |e: png::EncodingError| format!("reference: {e}");
        encoder.write_header().and_then(|mut w| w.write_image_data(&all)).map_err(say)?;
        Ok(out)
    }
}
