//! Restricted single-disk ZIP32. Directory and bounds are checked before opening any part.
//! Untouched parts can be copied compressed, including opaque VBA and embedded objects.
use super::{Error, Result};
use fid_io_reg::{Budget, Position};
use flate2::{write::DeflateEncoder, Compression, Decompress, FlushDecompress, Status};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

const BAD: Error = Error::Container;
const LIMIT: Error = Error::Limit;
const MAX_PART: usize = 256 << 20;
fn take<'a>(data: &'a [u8], pos: &mut usize, n: usize) -> Result<&'a [u8]> {
    let end = pos.checked_add(n).ok_or(BAD)?;
    let chunk = data.get(*pos..end).ok_or(BAD)?;
    *pos = end;
    Ok(chunk)
}
fn u16_at(data: &[u8], mut pos: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(take(data, &mut pos, 2)?.try_into().map_err(|_| BAD)?))
}
fn u32_at(data: &[u8], mut pos: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(take(data, &mut pos, 4)?.try_into().map_err(|_| BAD)?))
}
fn no_zip64(extra: &[u8]) -> Result<()> {
    let mut at = 0;
    while at < extra.len() {
        let (_, size) = match (u16_at(extra, at)?, u16_at(extra, at + 2)?) {
            (1, _) => return Err(BAD),
            other => other,
        };
        take(extra, &mut at, 4 + size as usize)?;
    }
    Ok(())
}
struct Entry<'a> {
    name: &'a str,
    method: u16,
    data: &'a [u8],
    size: usize,
    crc: u32,
}
/// Directory of vetted parts in original local-header order.
pub struct Package<'a> {
    entries: Vec<Entry<'a>>,
    index: BTreeMap<&'a str, usize>,
}
impl<'a> Package<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self> {
        if !data.starts_with(b"PK\x03\x04") {
            return Err(Error::Unknown);
        }
        if data.len() > 1 << 30 {
            return Err(LIMIT);
        }
        let eocd = (data.len().saturating_sub(65557)..=data.len().checked_sub(22).ok_or(BAD)?)
            .rev()
            .find(|&p| {
                u32_at(data, p) == Ok(0x06054b50)
                    && u16_at(data, p + 20).is_ok_and(|n| p + 22 + n as usize == data.len())
            })
            .ok_or(BAD)?;
        let tail = data.get(eocd..).ok_or(BAD)?;
        let count = u16_at(tail, 10)?;
        if count > 10000 {
            return Err(LIMIT);
        }
        let start = u32_at(tail, 16)? as usize;
        if u32_at(tail, 4)? != 0
            || u16_at(tail, 8)? != count
            || start.checked_add(u32_at(tail, 12)? as usize) != Some(eocd)
        {
            return Err(BAD);
        }
        let mut pos = start;
        let mut total = 0;
        let local = data.get(..start).ok_or(BAD)?;
        let mut names = BTreeSet::new();
        let mut entries = Vec::new();
        for _ in 0..count {
            let c = take(data, &mut pos, 46)?;
            let flags = u16_at(c, 8)?;
            let method = u16_at(c, 10)?;
            if u32_at(c, 0)? != 0x02014b50 || flags & !0x080e != 0 || !matches!(method, 0 | 8) || u16_at(c, 34)? != 0 {
                return Err(BAD);
            }
            let compressed = u32_at(c, 20)? as usize;
            let size = u32_at(c, 24)? as usize;
            if size > MAX_PART || size > compressed.saturating_mul(200) {
                return Err(LIMIT);
            }
            total += size;
            if total > 1 << 30 {
                return Err(LIMIT);
            }
            if method == 0 && compressed != size {
                return Err(BAD);
            }
            let raw = take(data, &mut pos, u16_at(c, 28)? as usize)?;
            let name = std::str::from_utf8(raw).map_err(|_| BAD)?;
            if name.len() > 1024
                || name.contains(['\\', ':', '\0'])
                || name.trim_end_matches('/').split('/').any(|s| matches!(s, "" | "." | ".."))
                || !names.insert(name.to_ascii_lowercase())
            {
                return Err(BAD);
            }
            no_zip64(take(data, &mut pos, u16_at(c, 30)? as usize)?)?;
            take(data, &mut pos, u16_at(c, 32)? as usize)?;
            let offset = u32_at(c, 42)? as usize;
            let mut cursor = offset;
            let l = take(local, &mut cursor, 30)?;
            if u32_at(l, 0)? != 0x04034b50
                || u16_at(l, 6)? != flags
                || u16_at(l, 8)? != method
                || take(local, &mut cursor, u16_at(l, 26)? as usize)? != raw
            {
                return Err(BAD);
            }
            no_zip64(take(local, &mut cursor, u16_at(l, 28)? as usize)?)?;
            let content = take(local, &mut cursor, compressed)?;
            let fields = if flags & 8 != 0 {
                if u32_at(local, cursor)? == 0x08074b50 {
                    cursor += 4
                }
                take(local, &mut cursor, 12)?
            } else {
                l.get(14..26).ok_or(BAD)?
            };
            if Some(fields) != c.get(16..28) {
                return Err(BAD);
            }
            entries.push((offset, cursor, Entry { name, method, data: content, size, crc: u32_at(c, 16)? }));
        }
        if pos != eocd {
            return Err(BAD);
        }
        entries.sort_by_key(|e| e.0);
        let mut end = 0;
        let mut pkg = Self { entries: vec![], index: BTreeMap::new() };
        for (start, next, e) in entries {
            if start < end {
                return Err(BAD);
            }
            end = next;
            pkg.index.insert(e.name, pkg.entries.len());
            pkg.entries.push(e);
        }
        Ok(pkg)
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.name)
    }
    pub fn has(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }
    /// Only open XML parts. No serializer or reader ever needs the contents of a binary part.
    pub fn xml(&self, name: &str, budget: &mut Budget) -> Result<Vec<u8>> {
        if !name.ends_with(".xml") && !name.ends_with(".rels") {
            return Err(BAD);
        }
        let e = self.index.get(name).and_then(|&i| self.entries.get(i)).ok_or(BAD)?;
        budget.charge_alloc((e.size + 1) as u64, Position::byte(0)).map_err(|_| LIMIT)?;
        let mut out = Vec::new();
        out.try_reserve_exact(e.size + 1).map_err(|_| LIMIT)?;
        if e.method == 8 {
            let mut dec = Decompress::new(false);
            out.resize(e.size + 1, 0);
            if dec.decompress(e.data, &mut out, FlushDecompress::Finish).map_err(|_| BAD)? != Status::StreamEnd
                || dec.total_in() != e.data.len() as u64
                || dec.total_out() != e.size as u64
            {
                return Err(BAD);
            }
            out.truncate(e.size);
        } else {
            out.extend_from_slice(e.data)
        }
        if crc32fast::hash(&out) != e.crc {
            return Err(BAD);
        }
        Ok(out)
    }
    /// Fixed DOS date 1980-01-01, UTF-8 names and level-6 raw DEFLATE for replacements.
    pub fn replace(&self, mut parts: BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
        let (mut out, mut central) = (vec![], vec![]);
        let mut total = 0;
        for e in &self.entries {
            let bytes;
            let mut updated;
            let entry = if let Some(data) = parts.remove(e.name) {
                if !e.name.ends_with(".xml") {
                    return Err(BAD);
                }
                if data.len() > MAX_PART {
                    return Err(LIMIT);
                }
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(6));
                encoder.write_all(&data).map_err(|_| BAD)?;
                bytes = encoder.finish().map_err(|_| BAD)?;
                updated =
                    Entry { name: e.name, method: 8, data: &bytes, size: data.len(), crc: crc32fast::hash(&data) };
                if data.len() > bytes.len().saturating_mul(200) {
                    updated.method = 0;
                    updated.data = &data;
                    write_member(&mut out, &mut central, &updated)?;
                    total += data.len();
                    continue;
                }
                &updated
            } else {
                e
            };
            total += entry.size;
            if total > 1 << 30 {
                return Err(LIMIT);
            }
            write_member(&mut out, &mut central, entry)?;
        }
        if total > 1 << 30 || out.len() + central.len() + 22 > 1 << 30 {
            return Err(LIMIT);
        }
        if !parts.is_empty() {
            return Err(BAD);
        }
        let count = self.entries.len() as u16;
        let offset = out.len() as u32;
        out.extend(&central);
        for word in [0x06054b50, 0, u32::from(count) * 65537, central.len() as u32, offset] {
            out.extend(word.to_le_bytes())
        }
        out.extend([0, 0]);
        Ok(out)
    }
}
fn write_member(out: &mut Vec<u8>, central: &mut Vec<u8>, e: &Entry<'_>) -> Result<()> {
    if out.len() + e.data.len() > 1 << 30 {
        return Err(LIMIT);
    }
    let offset = out.len() as u32;
    out.extend(b"PK\x03\x04");
    central.extend(b"PK\x01\x02\x14\x00");
    for buf in [&mut *out, &mut *central] {
        for n in [20_u16, 2048, e.method, 0, 33] {
            buf.extend(n.to_le_bytes())
        }
        for n in [e.crc, e.data.len() as u32, e.size as u32, e.name.len() as u32] {
            buf.extend(n.to_le_bytes())
        }
    }
    central.extend([0; 10]);
    central.extend(offset.to_le_bytes());
    central.extend(e.name.as_bytes());
    out.extend(e.name.as_bytes());
    out.extend(e.data);
    Ok(())
}
