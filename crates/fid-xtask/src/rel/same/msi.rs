//! What is in an `.msi` that `rel pkg-win` made: the streams of its compound file (Microsoft *\[MS-CFB\]*),
//! and the files of the cabinet among them (*\[MS-CAB\]*, MSZIP or not compressed). Anything unusual is an
//! error, never skipped.

use flate2::{Decompress, FlushDecompress, Status};
use std::collections::BTreeMap;

const END: u32 = 0xffff_fffe;
/// Longest cabinet block when unpacked.
const BLOCK: usize = 32 * 1024;

fn le16(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?)))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn size(n: u32) -> Option<usize> {
    usize::try_from(n).ok()
}

/// The sectors from `first` on, joined. `next` is the allocation table; a loop ends the reading.
fn chain(first: u32, next: &[u32], sector: impl Fn(u32) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let (mut at, mut out) = (first, Vec::new());
    for _ in 0..=next.len() {
        if at == END {
            return Some(out);
        }
        out.extend(sector(at)?);
        at = *next.get(size(at)?)?;
    }
    None
}

fn table(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).filter_map(|c| le32(c, 0)).collect()
}

/// The streams of a compound file by name. Folders in it are an error: a Windows Installer package has none.
pub fn streams(b: &[u8]) -> Option<BTreeMap<Vec<u16>, Vec<u8>>> {
    if b.get(..8)? != [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1] {
        return None;
    }
    let shift = le16(b, 30)?;
    if !matches!(shift, 9 | 12) || le16(b, 32)? != 6 {
        return None;
    }
    let length = 1_usize << shift;
    let sector = |n: u32| {
        let at = size(n)?.checked_add(1)?.checked_mul(length)?;
        // The last sector may be cut.
        let mut s = b.get(at..at.checked_add(length)?.min(b.len()))?.to_vec();
        s.resize(length, 0);
        Some(s)
    };
    // The list of the sectors with the allocation table: 109 in the header, the rest in a chain.
    let mut places = table(b.get(76..512)?);
    let mut more = le32(b, 68)?;
    for _ in 0..size(le32(b, 72)?)? {
        let mut part = table(&sector(more)?);
        more = part.pop()?;
        places.extend(part);
    }
    let mut fat = Vec::new();
    for place in places.into_iter().filter(|p| *p != u32::MAX) {
        fat.extend(table(&sector(place)?));
    }
    let read = |first: u32| chain(first, &fat, sector);
    let directory = read(le32(b, 48)?)?;
    let small_fat = table(&read(le32(b, 60)?).unwrap_or_default());
    let mut small = Vec::new();
    let mut out = BTreeMap::new();
    for (i, e) in directory.chunks_exact(128).enumerate() {
        let kind = *e.get(66)?;
        let (first, bytes) = (le32(e, 116)?, size(le32(e, 120)?)?);
        let name: Vec<u16> = e.get(..64)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let name = name.get(..(le16(e, 64)? / 2).saturating_sub(1))?.to_vec();
        let mut content = match kind {
            0 => continue,
            5 if i == 0 => {
                small = read(first).unwrap_or_default();
                continue;
            }
            2 if bytes == 0 => Vec::new(),
            2 if bytes < 4096 => chain(first, &small_fat, |n| {
                let at = size(n)?.checked_mul(64)?;
                small.get(at..at.checked_add(64)?).map(<[u8]>::to_vec)
            })?,
            2 => read(first)?,
            _ => return None,
        };
        if content.len() < bytes {
            return None;
        }
        content.truncate(bytes);
        if out.insert(name, content).is_some() {
            return None;
        }
    }
    Some(out)
}

/// The name of a stream as Windows Installer writes it: two letters in one character.
pub fn stream_name(name: &str, is_table: bool) -> Vec<u16> {
    let value = |c: char| match c {
        '0'..='9' => Some(c as u16 - 48),
        'A'..='Z' => Some(c as u16 - 65 + 10),
        'a'..='z' => Some(c as u16 - 97 + 36),
        '.' => Some(62),
        '_' => Some(63),
        _ => None,
    };
    let mut out: Vec<u16> = if is_table { vec![0x4840] } else { Vec::new() };
    let letters: Vec<char> = name.chars().collect();
    let mut at = 0;
    while let Some(c) = letters.get(at) {
        match (value(*c), letters.get(at + 1).copied().and_then(value)) {
            (Some(a), Some(b)) => {
                out.push(0x3800 + a + (b << 6));
                at += 1;
            }
            (Some(a), None) => out.push(0x4800 + a),
            (None, _) => out.push(*c as u16),
        }
        at += 1;
    }
    out
}

/// The files of a cabinet in their order: name and content.
pub fn cabinet(b: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    // One cabinet, with nothing reserved, before or after it.
    if b.get(..4)? != b"MSCF" || size(le32(b, 8)?)? != b.len() || le16(b, 30)? != 0 {
        return None;
    }
    let (folders, files) = (le16(b, 26)?, le16(b, 28)?);
    let mut content = Vec::new();
    for i in 0..folders {
        let at = 36 + i * 8;
        content.push(folder(b, size(le32(b, at)?)?, le16(b, at + 4)?, le16(b, at + 6)?)?);
    }
    let mut at = size(le32(b, 16)?)?;
    let mut out = Vec::new();
    for _ in 0..files {
        let (length, start) = (size(le32(b, at)?)?, size(le32(b, at + 4)?)?);
        let data = content.get(le16(b, at + 8)?)?.get(start..start.checked_add(length)?)?;
        let name = b.get(at + 16..)?;
        let name = name.get(..name.iter().take(260).position(|c| *c == 0)?)?;
        at += 16 + name.len() + 1;
        out.push((String::from_utf8(name.to_vec()).ok()?, data.to_vec()));
    }
    // Every byte of every folder belongs to a file.
    let named: usize = out.iter().map(|(_, d)| d.len()).sum();
    (named == content.iter().map(Vec::len).sum::<usize>()).then_some(out)
}

fn folder(b: &[u8], mut at: usize, blocks: usize, method: usize) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    for _ in 0..blocks {
        let (packed, plain) = (le16(b, at + 4)?, le16(b, at + 6)?);
        let data = b.get(at + 8..at.checked_add(8 + packed)?)?;
        at += 8 + packed;
        match method & 15 {
            0 => out.extend(data),
            1 => {
                let block = inflate(data.strip_prefix(b"CK")?, out.get(out.len().saturating_sub(BLOCK)..)?, plain)?;
                out.extend(block);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Unpacks one MSZIP block, which refers back into `before`, the 32 KiB in front of it. To the
/// decompressor that is a block without compression at the beginning of the data.
fn inflate(data: &[u8], before: &[u8], plain: usize) -> Option<Vec<u8>> {
    if plain > BLOCK {
        return None;
    }
    let n = u16::try_from(before.len()).ok()?;
    let input = [&[0][..], &n.to_le_bytes(), &(!n).to_le_bytes(), before, data].concat();
    // One byte of room more than it may need, so that too much is seen.
    let mut out = Vec::with_capacity(before.len() + plain + 1);
    let mut d = Decompress::new(false);
    let status = d.decompress_vec(&input, &mut out, FlushDecompress::Finish).ok()?;
    let whole = status == Status::StreamEnd && d.total_in() == input.len() as u64 && out.len() == before.len() + plain;
    whole.then(|| out.split_off(before.len()))
}
