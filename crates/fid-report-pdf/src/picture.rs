//! Pictures of a resolved report: PNG files that the report names by digest, and whose bytes the caller has.
//!
//! A PDF takes the compressed rows of a PNG as they are (PDF 32000-1 §7.4.4.4), so nothing here decodes a picture.
//! That holds for one kind of PNG only: three colours of 8 bits, neither interlaced nor transparent. No other kind is
//! read.

use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// The bytes of the PNG files that a report names, by their digest.
pub type Pictures = BTreeMap<Digest, Arc<[u8]>>;
/// For a report without a picture.
pub static NO_PICTURES: Pictures = Pictures::new();

/// Longest side in pixels.
pub const MAX_SIDE: u32 = 8_192;
const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A PNG that a page can show.
#[derive(Clone, PartialEq, Eq)]
pub struct Png {
    pub width: u32,
    pub height: u32,
    /// The whole file.
    pub file: Arc<[u8]>,
    /// The compressed rows, each with its filter: the content of all `IDAT` chunks.
    rows: Vec<u8>,
}

impl fmt::Debug for Png {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Png({} x {}, {} bytes)", self.width, self.height, self.file.len())
    }
}

/// The big-endian number at `at`.
fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

impl Png {
    /// `None` if `file` is no PNG of the kind that a page can show.
    pub fn read(file: &Arc<[u8]>) -> Option<Png> {
        let mut at = SIGNATURE.len();
        if file.get(..at)? != SIGNATURE {
            return None;
        }
        let (mut size, mut rows) = (None, Vec::new());
        loop {
            let length = usize::try_from(number(file, at)?).ok()?;
            let (kind, data) = (at.checked_add(4)?, at.checked_add(8)?);
            let end = data.checked_add(length)?;
            let content = file.get(data..end)?;
            match file.get(kind..data)? {
                b"IHDR" if size.is_none() && length == 13 => {
                    let sides = [number(content, 0)?, number(content, 4)?];
                    // Eight bits, three colours, the only compression and filter method, and not interlaced.
                    if content.get(8..)? != [8, 2, 0, 0, 0] || sides.iter().any(|s| !(1..=MAX_SIDE).contains(s)) {
                        return None;
                    }
                    size = Some(sides);
                }
                _ if size.is_none() => return None,
                b"IDAT" => rows.extend_from_slice(content),
                b"IEND" => break,
                // What a program must understand to show the picture.
                kind if kind.first()?.is_ascii_uppercase() => return None,
                b"tRNS" => return None,
                _ => {}
            }
            // The checksum of a chunk follows its content.
            at = end.checked_add(4)?;
        }
        let [width, height] = size?;
        (!rows.is_empty()).then(|| Png { width, height, file: Arc::clone(file), rows })
    }

    pub(crate) fn rows(&self) -> &[u8] {
        &self.rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        [&(content.len() as u32).to_be_bytes()[..], kind, content, &[0; 4]].concat()
    }
    fn header(width: u32, tail: [u8; 5]) -> Vec<u8> {
        chunk(b"IHDR", &[&width.to_be_bytes()[..], &3u32.to_be_bytes(), &tail].concat())
    }
    fn png(chunks: &[Vec<u8>]) -> Option<Png> {
        Png::read(&[SIGNATURE, &chunks.concat()].concat().into())
    }

    #[test]
    fn only_a_picture_that_a_page_can_show_is_read() {
        let rgb = [8, 2, 0, 0, 0];
        let (data, end) = (chunk(b"IDAT", b"ab"), chunk(b"IEND", b""));
        let good = png(&[header(5, rgb), chunk(b"sRGB", &[1]), data.clone(), chunk(b"IDAT", b"c"), end.clone()]);
        let good = good.map(|p| (p.width, p.height, p.rows));
        assert_eq!(good, Some((5, 3, b"abc".to_vec())));
        let bad = [
            // Transparent, of 16 bits, interlaced, too wide, without a side.
            vec![header(5, [8, 6, 0, 0, 0]), data.clone(), end.clone()],
            vec![header(5, [16, 2, 0, 0, 0]), data.clone(), end.clone()],
            vec![header(5, [8, 2, 0, 0, 1]), data.clone(), end.clone()],
            vec![header(MAX_SIDE + 1, rgb), data.clone(), end.clone()],
            vec![header(0, rgb), data.clone(), end.clone()],
            vec![header(5, rgb), chunk(b"tRNS", &[0; 6]), data.clone(), end.clone()],
            vec![header(5, rgb), chunk(b"PLTE", &[0; 6]), data.clone(), end.clone()],
            // No header, no rows, no end.
            vec![data.clone(), end.clone()],
            vec![header(5, rgb), end],
            vec![header(5, rgb), data],
        ];
        for (i, chunks) in bad.iter().enumerate() {
            assert!(png(chunks).is_none(), "{i}");
        }
        assert!(Png::read(&b"GIF89a".as_slice().into()).is_none());
    }
}
