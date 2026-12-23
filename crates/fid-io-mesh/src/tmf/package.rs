//! OPC subset: bounded ZIP32, stored or raw DEFLATE. No filesystem extraction.
use super::*;
use std::io::Read;

fn slice(b: &[u8], start: usize, len: usize) -> TmfResult<&[u8]> {
    b.get(start..start.checked_add(len).ok_or("malformed")?).ok_or_else(|| "malformed".into())
}
fn u16_at(b: &[u8], off: usize) -> TmfResult<u16> {
    Ok(u16::from_le_bytes(slice(b, off, 2)?.try_into().map_err(|_| "malformed")?))
}
fn u32_at(b: &[u8], off: usize) -> TmfResult<u32> {
    Ok(u32::from_le_bytes(slice(b, off, 4)?.try_into().map_err(|_| "malformed")?))
}
fn ratio(size: usize, packed: usize) -> TmfResult<()> {
    if size > packed.saturating_mul(200) {
        return Err(Error::limit("compression_ratio"));
    }
    Ok(())
}
struct Entry<'a> {
    packed: &'a [u8],
    method: u16,
    crc: u32,
    size: usize,
}
pub(super) struct Package<'a> {
    parts: BTreeMap<&'a str, Entry<'a>>,
    /// What all parts together unpack to, as the directory states and [`Package::part`] checks.
    pub unpacked: u64,
}
impl<'a> Package<'a> {
    pub fn open(data: &'a [u8], budget: &mut Budget) -> TmfResult<Self> {
        let end = data.len().checked_sub(22).ok_or("malformed")?;
        let dir = (end.saturating_sub(65535)..=end)
            .rev()
            .find(|&i| {
                data.get(i..i + 4) == Some(b"PK\x05\x06") && u16_at(data, i + 20).is_ok_and(|n| i + n as usize == end)
            })
            .ok_or("malformed")?;
        let count = usize::from(u16_at(data, dir + 10)?);
        if count > 10000 {
            return Err(Error::limit("entries"));
        }
        let start = u32_at(data, dir + 16)? as usize;
        if u32_at(data, dir + 4)? != 0
            || u16_at(data, dir + 8)? as usize != count
            || start.checked_add(u32_at(data, dir + 12)? as usize) != Some(dir)
        {
            return Err("malformed".into());
        }
        let mut offset = start;
        let mut total = 0u64;
        let mut map = BTreeMap::new();
        let mut spans = Vec::new();
        for _ in 0..count {
            let header = slice(data, offset, 46)?;
            if !header.starts_with(b"PK\x01\x02") || u16_at(header, 34)? != 0 {
                return Err("malformed".into());
            }
            let flags = u16_at(header, 8)?;
            let method = u16_at(header, 10)?;
            let crc = u32_at(header, 16)?;
            let packed = u32_at(header, 20)? as usize;
            let size = u32_at(header, 24)? as usize;
            ratio(size, packed)?;
            total = total.checked_add(size as u64).ok_or("limit_exceeded")?;
            if total > budget.limits().bytes() {
                return Err(Error::limit("bytes"));
            }
            if flags & !0x080e != 0 || !matches!(method, 0 | 8) || (method == 0 && size != packed) {
                return Err("malformed".into());
            }
            let n = usize::from(u16_at(header, 28)?);
            let raw = slice(data, offset + 46, n)?;
            let name = std::str::from_utf8(raw).map_err(|_| "malformed")?;
            if name.len() > 1024
                || name.contains(['\\', '\0', ':'])
                || name.strip_suffix('/').unwrap_or(name).split('/').any(|p| matches!(p, "" | "." | ".."))
            {
                return Err("malformed".into());
            }
            let at = u32_at(header, 42)? as usize;
            let local = slice(data, at, 30)?;
            if !local.starts_with(b"PK\x03\x04")
                || u16_at(local, 6)? != flags
                || u16_at(local, 8)? != method
                || usize::from(u16_at(local, 26)?) != n
                || slice(data, at + 30, n)? != raw
                || (flags & 8 == 0 && slice(header, 16, 12)? != slice(local, 14, 12)?)
            {
                return Err("malformed".into());
            }
            let body = at + 30 + n + usize::from(u16_at(local, 28)?);
            let bytes = slice(data, body, packed)?;
            if body + packed > start {
                return Err("malformed".into());
            }
            spans.push((at, body + packed));
            budget.charge_alloc(160, Position::byte(offset as u64))?;
            if map.insert(name, Entry { packed: bytes, method, crc, size }).is_some() {
                return Err("malformed".into());
            }
            offset += 46 + n + usize::from(u16_at(header, 30)?) + usize::from(u16_at(header, 32)?);
        }
        spans.sort_unstable();
        if offset != dir || spans.windows(2).any(|p| matches!(p,[a,b] if a.1>b.0)) {
            return Err("malformed".into());
        }
        Ok(Self { parts: map, unpacked: total })
    }
    pub fn part(&self, name: &str, budget: &mut Budget) -> TmfResult<Vec<u8>> {
        let e = self.parts.get(name).ok_or("malformed")?;
        let mut out = vec![];
        if e.method == 0 {
            budget.charge_alloc(e.size as u64, Position::byte(0))?;
            out.extend_from_slice(e.packed);
        } else {
            let mut reader = flate2::read::DeflateDecoder::new(e.packed);
            let mut chunk = vec![0; 65536];
            loop {
                let n = reader.read(&mut chunk).map_err(|_| "malformed")?;
                if n == 0 {
                    break;
                }
                let new_len = out.len().checked_add(n).ok_or("limit_exceeded")?;
                ratio(new_len, reader.total_in() as usize)?;
                if new_len > e.size {
                    return Err("malformed".into());
                }
                budget.charge_alloc(n as u64, Position::byte(reader.total_in()))?;
                out.try_reserve(n).map_err(|_| "limit_exceeded")?;
                out.extend_from_slice(chunk.get(..n).ok_or("malformed")?);
            }
            if reader.total_in() != e.packed.len() as u64 {
                return Err("malformed".into());
            }
        }
        if out.len() != e.size || crc32fast::hash(&out) != e.crc {
            return Err("malformed".into());
        }
        Ok(out)
    }
}
fn short(out: &mut Vec<u8>, value: u16) {
    out.extend(value.to_le_bytes())
}
fn long(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes())
}
fn size32(size: usize) -> TmfResult<u32> {
    u32::try_from(size).map_err(|_| "limit_exceeded".into())
}
pub(super) fn write(parts: &[(&str, &[u8])]) -> TmfResult<Vec<u8>> {
    let mut out = vec![];
    let mut central = vec![];
    for &(name, bytes) in parts {
        let offset = size32(out.len())?;
        let mut fields = Vec::new();
        for v in [20, 0x800, 0, 0, 33] {
            short(&mut fields, v);
        }
        long(&mut fields, crc32fast::hash(bytes));
        long(&mut fields, size32(bytes.len())?);
        long(&mut fields, size32(bytes.len())?);
        short(&mut fields, u16::try_from(name.len()).map_err(|_| "limit_exceeded")?);
        short(&mut fields, 0);
        out.extend(b"PK\x03\x04");
        out.extend(&fields);
        out.extend(name.as_bytes());
        out.extend(bytes);
        central.extend(b"PK\x01\x02");
        short(&mut central, 20);
        central.extend(&fields);
        central.extend([0u8; 10]);
        long(&mut central, offset);
        central.extend(name.as_bytes());
    }
    let start = size32(out.len())?;
    out.extend(&central);
    out.extend(b"PK\x05\x06");
    long(&mut out, 0);
    let count = u16::try_from(parts.len()).map_err(|_| "limit_exceeded")?;
    short(&mut out, count);
    short(&mut out, count);
    long(&mut out, size32(central.len())?);
    long(&mut out, start);
    short(&mut out, 0);
    Ok(out)
}
