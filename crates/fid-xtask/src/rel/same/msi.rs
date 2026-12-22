//! What is in an `.msi` that `rel pkg-win` made: the streams of its compound file (Microsoft *\[MS-CFB\]*),
//! and the files of the cabinet among them (*\[MS-CAB\]*, MSZIP or not compressed). Anything unusual is an
//! error, never skipped.

use flate2::{Decompress, FlushDecompress, Status};
use std::collections::{BTreeMap, BTreeSet};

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

/// The numbers of the sectors from `first` on. `next` is the allocation table; a loop ends the reading.
fn chain(first: u32, next: &[u32]) -> Option<Vec<usize>> {
    let (mut at, mut out) = (first, Vec::new());
    for _ in 0..=next.len() {
        if at == END {
            return Some(out);
        }
        let n = size(at)?;
        out.push(n);
        at = *next.get(n)?;
    }
    None
}

fn table(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).filter_map(|c| le32(c, 0)).collect()
}

/// A file and which of its bytes have been read.
struct Parts<'a> {
    b: &'a [u8],
    seen: Vec<bool>,
    /// Length of a sector.
    sector: usize,
}

impl Parts<'_> {
    /// The first `bytes` of these places in the file, each of which has `length` bytes.
    fn take(&mut self, places: &[usize], length: usize, bytes: usize) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        for at in places {
            let n = length.min(bytes - out.len());
            let part = *at..at.checked_add(n)?;
            out.extend(self.b.get(part.clone())?);
            // No two things are at one place.
            for seen in self.seen.get_mut(part)? {
                if std::mem::replace(seen, true) {
                    return None;
                }
            }
        }
        (out.len() == bytes).then_some(out)
    }

    /// Where sector `n` begins.
    fn place(&self, n: usize) -> Option<usize> {
        n.checked_add(1)?.checked_mul(self.sector)
    }

    /// Whole sectors.
    fn sectors(&mut self, numbers: &[usize]) -> Option<Vec<u8>> {
        let places: Vec<usize> = numbers.iter().map(|n| self.place(*n)).collect::<Option<_>>()?;
        self.take(&places, self.sector, places.len().checked_mul(self.sector)?)
    }
}

/// A compound file as it was read.
pub struct Compound {
    /// The streams by name, and the class of the file under the empty name.
    pub streams: BTreeMap<Vec<u16>, Vec<u8>>,
    /// The store of the small streams, each byte with whether a stream has it.
    pub small: Vec<(u8, bool)>,
    /// Three numbers in the head that nothing depends on: the minor version, the count of transactions, and
    /// how the list of the table's sectors ends.
    pub head: [u32; 3],
    /// The first byte that is not zero and in no stream and not in that store.
    pub outside: Option<usize>,
}

impl Compound {
    /// What this file has outside its streams must be nothing, or what `approved` has at the same place.
    ///
    /// The library of Windows that WiX uses writes over old small streams without cleaning the ends of their
    /// sectors, so remains of its own earlier tables are in every `.msi` it makes. msitools leaves none.
    pub fn hides_nothing_new(&self, approved: &Compound) -> Result<(), String> {
        if self.head != approved.head {
            return Err(format!("its head has {:?} and the approved one {:?}", self.head, approved.head));
        }
        if let Some(at) = self.outside {
            return Err(format!("the byte at {at} is in no stream and not zero"));
        }
        let old = |i: usize| approved.small.get(i).map(|(b, _)| *b);
        let new = self.small.iter().enumerate().find(|(i, (b, seen))| !seen && *b != 0 && old(*i) != Some(*b));
        match new {
            Some((at, _)) => {
                Err(format!("byte {at} of its small sectors is in no stream and not in the approved file"))
            }
            None => Ok(()),
        }
    }
}

/// The mark for "no entry" in the links of the directory.
const NONE: u32 = u32::MAX;

/// How the names in a directory are ordered: the shorter first, then by their capital letters.
fn rank(name: &[u16]) -> (usize, Vec<u16>) {
    let capital = |u: &u16| {
        let Some(c) = char::from_u32(u32::from(*u)) else { return *u };
        let mut all = c.to_uppercase();
        match (all.next().map(|c| u16::try_from(u32::from(c))), all.next()) {
            (Some(Ok(one)), None) => one,
            _ => *u,
        }
    };
    (name.len(), name.iter().map(capital).collect())
}

/// Whether each used entry can be found from the root by its name, as Windows looks for it: at each entry it
/// goes left for a smaller name and right for a larger one. `entries` has the name and links (left, right,
/// below) of the used ones.
fn all_found(entries: &BTreeMap<u32, (Vec<u16>, [u32; 3])>) -> Option<()> {
    let (_, [NONE, NONE, first]) = entries.get(&0)? else { return None };
    // From left to right; the names have to go up.
    let (mut open, mut at, mut found) = (Vec::new(), *first, 0);
    let mut last: Option<(usize, Vec<u16>)> = None;
    loop {
        while at != NONE {
            // A ring comes here more often than there are entries.
            if open.len() > entries.len() {
                return None;
            }
            open.push(at);
            at = entries.get(&at)?.1[0];
        }
        let Some(here) = open.pop() else { break };
        let (name, [_, right, below]) = entries.get(&here)?;
        let rank = rank(name);
        if *below != NONE || last.is_some_and(|l| l >= rank) {
            return None;
        }
        last = Some(rank);
        found += 1;
        at = *right;
    }
    (found + 1 == entries.len()).then_some(())
}

/// Reads a compound file. Folders in it are an error: a Windows Installer package has none.
pub fn read(b: &[u8]) -> Option<Compound> {
    if b.get(..8)? != [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1] {
        return None;
    }
    let shift = le16(b, 30)?;
    // Streams of less than 4096 bytes are in the store for small ones.
    if !matches!(shift, 9 | 12) || le16(b, 32)? != 6 || le32(b, 56)? != 4096 {
        return None;
    }
    let mut parts = Parts { b, seen: vec![false; b.len()], sector: 1 << shift };
    parts.take(&[0], 512, 512)?;
    let version = if shift == 9 { 3 } else { 4 };
    let zero = |from: usize, to: usize| b.get(from..to).is_some_and(|b| b.iter().all(|b| *b == 0));
    if le16(b, 26)? != version || le16(b, 28)? != 0xfffe || !zero(8, 24) || !zero(34, 40) {
        return None;
    }
    // The list of the sectors with the allocation table: 109 in the header, the rest in a chain.
    let mut places = table(b.get(76..512)?);
    let mut more = le32(b, 68)?;
    let mut lists = Vec::new();
    for _ in 0..size(le32(b, 72)?)? {
        lists.push(size(more)?);
        let mut part = table(&parts.sectors(&[size(more)?])?);
        more = part.pop()?;
        places.extend(part);
    }
    if !matches!(more, END | NONE) {
        return None;
    }
    let head = [u32::try_from(le16(b, 24)?).ok()?, le32(b, 52)?, more];
    let places: Vec<usize> = places.into_iter().filter(|p| *p != u32::MAX).map(size).collect::<Option<_>>()?;
    let fat = table(&parts.sectors(&places)?);
    let directory_at = chain(le32(b, 48)?, &fat)?;
    let small_fat_at = chain(le32(b, 60)?, &fat)?;
    let directory_count = if version == 3 { 0 } else { directory_at.len() };
    if [size(le32(b, 40)?)?, size(le32(b, 44)?)?, size(le32(b, 64)?)?]
        != [directory_count, places.len(), small_fat_at.len()]
    {
        return None;
    }
    let directory = parts.sectors(&directory_at)?;
    let small_fat = table(&parts.sectors(&small_fat_at)?);
    // Which entries of the two tables something has.
    let mut in_use: BTreeSet<usize> = [directory_at, small_fat_at].concat().into_iter().collect();
    let mut small_in_use: BTreeSet<usize> = BTreeSet::new();
    let (mut small, mut used): (Vec<usize>, usize) = (Vec::new(), 0);
    let (mut out, mut entries) = (BTreeMap::new(), BTreeMap::new());
    for (i, e) in directory.chunks_exact(128).enumerate() {
        let zero = |from: usize, to: usize| e.get(from..to).is_some_and(|b| b.iter().all(|b| *b == 0));
        let (kind, name_length) = (*e.get(66)?, le16(e, 64)?);
        if kind == 0 {
            // Not used: nothing but the marks for "no neighbour".
            let marks = e.get(68..80)?;
            if !zero(0, 68) || !zero(80, 128) || !(zero(68, 80) || marks.iter().all(|b| *b == 0xff)) {
                return None;
            }
            continue;
        }
        let (first, bytes) = (le32(e, 116)?, size(le32(e, 120)?)?);
        let name: Vec<u16> = e.get(..64)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let name = name.get(..(name_length / 2).checked_sub(1)?)?.to_vec();
        // A colour is 0 or 1. It is of use only to a program that puts entries in.
        if !zero(name_length, 64) || !zero(124, 128) || *e.get(67)? > 1 {
            return None;
        }
        let links = [le32(e, 68)?, le32(e, 72)?, le32(e, 76)?];
        entries.insert(u32::try_from(i).ok()?, (name.clone(), links));
        let content = match kind {
            5 if i == 0 => {
                let sectors = if bytes == 0 { Vec::new() } else { chain(first, &fat)? };
                // As long as it says; the last sector may have a rest.
                if sectors.len() != bytes.div_ceil(parts.sector) {
                    return None;
                }
                used = bytes.div_ceil(64);
                in_use.extend(&sectors);
                for n in sectors {
                    let at = parts.place(n)?;
                    small.extend((0..parts.sector / 64).map(|k| at + k * 64));
                }
                out.insert(Vec::new(), e.get(80..96)?.to_vec());
                continue;
            }
            // A stream has no class, no flags and no times.
            2 if !zero(80, 116) || name.is_empty() => return None,
            2 if bytes == 0 => Vec::new(),
            2 if bytes < 4096 => {
                let numbers = chain(first, &small_fat)?;
                small_in_use.extend(&numbers);
                let places: Vec<usize> =
                    numbers.iter().map(|n| small.get(..used)?.get(*n).copied()).collect::<Option<_>>()?;
                parts.take(&places, 64, bytes)?
            }
            2 => {
                let numbers = chain(first, &fat)?;
                in_use.extend(&numbers);
                let places: Vec<usize> = numbers.iter().map(|n| parts.place(*n)).collect::<Option<_>>()?;
                parts.take(&places, parts.sector, bytes)?
            }
            _ => return None,
        };
        if out.insert(name, content).is_some() {
            return None;
        }
    }
    all_found(&entries)?;
    // The others say what they are: the tables themselves, or free.
    let marked = |table: &[u32], in_use: &BTreeSet<usize>| {
        table.iter().enumerate().filter(|(i, _)| !in_use.contains(i)).all(|(i, next)| {
            let want = match i {
                i if places.contains(&i) => 0xffff_fffd,
                i if lists.contains(&i) => 0xffff_fffc,
                _ => NONE,
            };
            *next == want
        })
    };
    // Behind the end of the store osslsigncode writes one that ends a chain and that nothing leads to.
    let small_free = |(i, n): (usize, &u32)| small_in_use.contains(&i) || *n == NONE || (*n == END && i >= used);
    if !marked(&fat, &in_use) || !small_fat.iter().enumerate().all(small_free) {
        return None;
    }
    let mut store = Vec::new();
    for at in small {
        for i in at..at.checked_add(64)? {
            store.push((*b.get(i)?, *parts.seen.get(i)?));
            // Looked at there, and at no other place.
            *parts.seen.get_mut(i)? = true;
        }
    }
    let outside = b.iter().zip(&parts.seen).position(|(b, seen)| !seen && *b != 0);
    Some(Compound { streams: out, small: store, head, outside })
}

/// MD5 (RFC 1321) as the four numbers of the table `MsiFileHash`. Not for security: Windows Installer
/// compares files with it when it repairs.
pub fn md5(data: &[u8]) -> [u32; 4] {
    const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    #[rustfmt::skip]
    const SINES: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let mut message = data.to_vec();
    message.push(0x80);
    message.resize((message.len() + 8).next_multiple_of(64) - 8, 0);
    message.extend((data.len() as u64).wrapping_mul(8).to_le_bytes());
    for block in message.chunks_exact(64) {
        let words = table(block);
        let [mut a, mut b, mut c, mut d] = state;
        for (i, sine) in SINES.iter().enumerate() {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let sum = a.wrapping_add(f).wrapping_add(*sine).wrapping_add(words.get(g).copied().unwrap_or(0));
            let next = b.wrapping_add(sum.rotate_left(TURNS[i / 16][i % 4]));
            (a, d, c, b) = (d, c, b, next);
        }
        for (s, n) in state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(n);
        }
    }
    state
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

/// The files of a cabinet in their order: name and content. Its parts have to follow each other without a gap
/// (head, list of the folders, list of the files, folders), and so do the files in each folder.
pub fn cabinet(b: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    // One cabinet of version 1.3, with nothing reserved, before or after it.
    let reserved = [4, 12, 20].iter().any(|at| le32(b, *at) != Some(0));
    if b.get(..4)? != b"MSCF" || size(le32(b, 8)?)? != b.len() || reserved {
        return None;
    }
    if b.get(24..26)? != [3, 1] || le16(b, 30)? != 0 || le16(b, 34)? != 0 {
        return None;
    }
    let (folders, files) = (le16(b, 26)?, le16(b, 28)?);
    let mut at = 36 + folders * 8;
    if size(le32(b, 16)?)? != at {
        return None;
    }
    let mut list = Vec::new();
    for _ in 0..files {
        let (length, start, folder) = (size(le32(b, at)?)?, size(le32(b, at + 4)?)?, le16(b, at + 8)?);
        let name = b.get(at + 16..)?;
        let name = name.get(..name.iter().take(260).position(|c| *c == 0)?)?;
        at += 16 + name.len() + 1;
        list.push((String::from_utf8(name.to_vec()).ok()?, folder, start, length));
    }
    let mut content = Vec::new();
    for i in 0..folders {
        let row = 36 + i * 8;
        if size(le32(b, row)?)? != at {
            return None;
        }
        let (data, end) = folder(b, at, le16(b, row + 4)?, le16(b, row + 6)?)?;
        content.push((data, 0));
        at = end;
    }
    if at != b.len() {
        return None;
    }
    let mut out = Vec::new();
    for (name, folder, start, length) in list {
        let (data, taken) = content.get_mut(folder)?;
        if start != *taken {
            return None;
        }
        *taken = start.checked_add(length)?;
        out.push((name, data.get(start..*taken)?.to_vec()));
    }
    // Every byte of every folder belongs to a file.
    content.iter().all(|(data, taken)| data.len() == *taken).then_some(out)
}

/// The content of a folder, and where its last block ends.
fn folder(b: &[u8], mut at: usize, blocks: usize, method: usize) -> Option<(Vec<u8>, usize)> {
    let mut out: Vec<u8> = Vec::new();
    for _ in 0..blocks {
        let (packed, plain) = (le16(b, at + 4)?, le16(b, at + 6)?);
        let data = b.get(at + 8..at.checked_add(8 + packed)?)?;
        at += 8 + packed;
        match method {
            0 if packed == plain => out.extend(data),
            1 => {
                let block = inflate(data.strip_prefix(b"CK")?, out.get(out.len().saturating_sub(BLOCK)..)?, plain)?;
                out.extend(block);
            }
            _ => return None,
        }
    }
    Some((out, at))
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::compare;
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/../../fixtures/rel/same/{name}.msi", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn put(b: &mut [u8], at: usize, new: u32) {
        b[at..at + 4].copy_from_slice(&new.to_le_bytes());
    }

    /// Where each entry of the directory is in the file, by the name of its stream; the root first.
    fn entries(b: &[u8]) -> Vec<(usize, Vec<u16>)> {
        let fat: Vec<u32> = table(&b[76..512])
            .into_iter()
            .filter(|n| *n != u32::MAX)
            .flat_map(|n| table(&b[(n as usize + 1) * 512..(n as usize + 2) * 512]))
            .collect();
        let sectors = chain(le32(b, 48).unwrap(), &fat).unwrap();
        let places = sectors.iter().flat_map(|n| (0..4).map(move |k| (n + 1) * 512 + k * 128));
        let name = |at: usize| table_name(&b[at..at + 128]);
        places.filter(|at| b[at + 66] != 0).map(|at| (at, name(at))).collect()
    }

    fn table_name(e: &[u8]) -> Vec<u16> {
        let units = e[..64].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
        units.take(le16(e, 64).unwrap() / 2 - 1).collect()
    }

    /// Links the entries anew: each one is the right neighbour of the one before it in this order.
    fn linked(b: &[u8], order: impl Fn(&mut Vec<Vec<u16>>)) -> Vec<u8> {
        let mut b = b.to_vec();
        let all = entries(&b);
        let mut names: Vec<Vec<u16>> = all[1..].iter().map(|e| e.1.clone()).collect();
        names.sort_by_key(|n| (n.len(), n.clone()));
        order(&mut names);
        let number = |name: &Vec<u16>| all.iter().position(|e| e.1 == *name).unwrap();
        put(&mut b, all[0].0 + 76, number(&names[0]) as u32);
        for (i, name) in names.iter().enumerate() {
            let at = all[number(name)].0;
            put(&mut b, at + 68, u32::MAX);
            put(&mut b, at + 72, names.get(i + 1).map_or(u32::MAX, |n| number(n) as u32));
        }
        b
    }

    /// Windows finds a stream by going from entry to entry. One that it cannot reach is not there for it, for
    /// example the table that refuses an older version.
    #[test]
    fn every_stream_can_be_found_by_windows() {
        let (before, after) = (fixture("before"), fixture("after"));
        assert_eq!(compare("a.msi", &before, &linked(&after, |_| ())), Ok(()));
        let names: Vec<Vec<u16>> = entries(&after)[1..].iter().map(|e| e.1.clone()).collect();
        assert!(names.contains(&stream_name("Feature", true)));
        for name in &names {
            let hidden = linked(&after, |n| n.retain(|n| n != name));
            assert!(compare("a.msi", &before, &hidden).is_err(), "{name:x?}");
        }
        // Not where Windows looks for it.
        assert!(compare("a.msi", &before, &linked(&after, |n| n.swap(3, 4))).is_err());
        assert!(compare("a.msi", &before, &linked(&after, |n| n.reverse())).is_err());
        let all = entries(&after);
        let changed = |at: usize, new: u32| {
            let mut b = after.clone();
            put(&mut b, at, new);
            compare("a.msi", &before, &b)
        };
        // A ring, an entry that does not exist, a stream with streams in it, neighbours of the root.
        for (at, new) in [
            (all[3].0 + 68, 1),
            (all[3].0 + 72, 0),
            (all[3].0 + 72, 4000),
            (all[3].0 + 76, 1),
            (all[0].0 + 68, 1),
            (all[0].0 + 72, 1),
            (all[0].0 + 76, u32::MAX),
        ] {
            assert!(changed(at, new).is_err(), "{at} {new}");
        }
        // Where small streams end, and how much of their store there is.
        // Every byte of the head, and every number of the list of sectors.
        for at in 0..512 {
            let mut b = after.clone();
            b[at] ^= 1;
            assert!(compare("a.msi", &before, &b).is_err(), "{at}");
        }
        let list = (le32(&after, 76).unwrap() as usize + 1) * 512;
        for at in list..list + 512 {
            let mut b = after.clone();
            b[at] ^= 1;
            assert!(compare("a.msi", &before, &b).is_err(), "{at}");
        }
        assert!(changed(56, 512).is_err());
        assert!(changed(56, 8192).is_err());
        assert!(changed(all[0].0 + 120, 64).is_err());
    }

    /// A cabinet of two files without compression, with something between the parts.
    fn small_cabinet(gap: usize, second_at: u32) -> Vec<u8> {
        let mut b = vec![0; 36];
        b[..4].copy_from_slice(b"MSCF");
        b[24..30].copy_from_slice(&[3, 1, 1, 0, 2, 0]);
        put(&mut b, 16, 44);
        b.extend([0, 0, 0, 0, 1, 0, 0, 0]);
        for (name, start) in [(b"a\0", 0_u32), (b"b\0", second_at)] {
            b.extend([&3_u32.to_le_bytes()[..], &start.to_le_bytes(), &[0; 8], name].concat());
        }
        b.extend(vec![7; gap]);
        let data = b.len() as u32;
        put(&mut b, 36, data);
        b.extend([0, 0, 0, 0, 6, 0, 6, 0, 1, 2, 3, 4, 5, 6]);
        let all = b.len() as u32;
        put(&mut b, 8, all);
        b
    }

    #[test]
    fn a_cabinet_has_no_gaps_and_no_file_twice() {
        let files = cabinet(&small_cabinet(0, 3)).unwrap();
        assert_eq!(files, [("a".to_string(), vec![1, 2, 3]), ("b".to_string(), vec![4, 5, 6])]);
        assert_eq!(cabinet(&small_cabinet(1, 3)), None);
        // The second file on top of the first; as long together as the folder.
        assert_eq!(cabinet(&small_cabinet(0, 0)), None);
        assert_eq!(cabinet(&small_cabinet(0, 2)), None);
        for reserved in [4, 12, 20, 24, 30, 34] {
            let mut b = small_cabinet(0, 3);
            b[reserved] ^= 1;
            assert_eq!(cabinet(&b), None, "{reserved}");
        }
    }

    /// The examples of RFC 1321, appendix A.5, and one of two blocks.
    #[test]
    fn md5_of_the_examples() {
        let hex = |data: &str| {
            md5(data.as_bytes()).iter().flat_map(|n| n.to_le_bytes()).fold(String::new(), |s, b| format!("{s}{b:02x}"))
        };
        assert_eq!(hex(""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex("message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(
            hex("12345678901234567890123456789012345678901234567890123456789012345678901234567890"),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }
}
