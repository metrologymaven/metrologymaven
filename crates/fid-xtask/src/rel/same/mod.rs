//! Whether a file is the approved one with nothing but the signature of a system added (spec nodes
//! `ECO.REL.SIGN.CUSTODY` and `ECO.REL.SIGN.OSSIGN`).
//!
//! A signature changes known parts of a file. Both files are brought to the form without them and then
//! compared byte for byte, which leaves no room that a digest over chosen parts would leave:
//!
//! - **Windows programs** (PE): the checksum, the entry of the certificate table and that table, which
//!   has to be the end of the file. These are what Authenticode leaves out of its own digest: "the
//!   checksum, certificate table RVA, certificate table size and the attribute certificate table"
//!   (Microsoft Learn, *Understanding PE signatures*). Up to 7 zeros may stand before the table.
//! - **macOS programs** (64-bit Mach-O): the load command `LC_CODE_SIGNATURE`, the data it names at the end
//!   of `__LINKEDIT`, and the size of that segment. Up to 15 zeros may stand before the data. The linker
//!   signs programs for Apple silicon ad hoc already, so both files may have one.
//! - **`.rpm`**: the signatures in the second of its four parts, the signature header (*V4 Package format*,
//!   rpm.org). Its other tags, the lead, the header and the payload have to be the same.
//!
//! **Packages** are made again from the signed programs, so more than an outer signature differs ([`compare`]):
//!
//! | Package | What has to be the same | What may differ |
//! |---|---|---|
//! | `.zip`, `.tar.gz` | paths, rights, links, every file; the archive has to be the one that our builder makes of its content | programs in their signature; `install-manifest.json` in the digests and sizes of those |
//! | `.msi` | every table and stream, every file | the same, and: its signature, the sizes and hashes in the tables `File` and `MsiFileHash`, which have to be those of its files, the package code and two times, the dates, attributes and checksums in its cabinet |
//! | `.rpm` | lead, header, payload, the tags of the signature header | the signatures in that |
//! | `.dmg`, `.pkg` | **not proven**: these are refused | |
//!
//! An `.msi` with a byte outside its streams that is not zero is refused, unless the approved one has the same
//! at the same place among its small streams: the library of Windows leaves remains of its own tables there.
//!
//! Of the signature itself only the form is looked at: nothing else may be beside or behind its parts, and a
//! macOS program may have no entitlements. That it is good is for the tools of the system. A PKCS #7
//! signature has places of its own that are not signed (the unsigned attributes, where the timestamp is);
//! what is in them is not compared.

mod msi;
mod package;

pub use package::{compare, programs};
use std::fmt;
use std::process::ExitCode;

pub const USAGE: &str = "usage: cargo xtask rel same <approved file> <signed file>";

/// Why two files are not the same but for a signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Differ {
    /// More than a signature differs.
    Content,
    /// The file is not of a kind, or not in a form, that this module knows. Never taken for the same.
    Unknown(String),
}

impl fmt::Display for Differ {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Differ::Content => write!(f, "more than its signature differs"),
            Differ::Unknown(why) => write!(f, "cannot be compared: {why}"),
        }
    }
}

const MACHO_64: [u8; 4] = 0xfeed_facf_u32.to_le_bytes();
const RPM: [u8; 4] = [0xed, 0xab, 0xee, 0xdb];

/// Whether this is a program for Windows or macOS, of any kind, also one that this module cannot compare.
fn is_program(b: &[u8]) -> bool {
    // 64 and 32 bits in both byte orders, and several in one.
    const MACHO: [[u8; 4]; 5] = [
        MACHO_64,
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xfe, 0xed, 0xfa, 0xce],
        [0xca, 0xfe, 0xba, 0xbe],
    ];
    b.starts_with(b"MZ") || MACHO.iter().any(|m| b.starts_with(m))
}

/// Whether `after` is `before` with nothing but a signature added or replaced.
pub fn but_for_signature(before: &[u8], after: &[u8]) -> Result<(), Differ> {
    if before == after {
        return Ok(());
    }
    let (kind, padding) = match before.get(..4) {
        Some(m) if m.starts_with(b"MZ") => (pe as fn(&[u8]) -> Result<Vec<u8>, Differ>, 7),
        Some(m) if m == MACHO_64 => (macho as _, 15),
        Some(m) if m == RPM => (rpm as _, 0),
        _ => return Err(Differ::Content),
    };
    // Two files of different kinds.
    let magic = if before.starts_with(b"MZ") { 2 } else { 4 };
    if before.get(..magic) != after.get(..magic) {
        return Err(Differ::Content);
    }
    let (before, after) = (kind(before)?, kind(after)?);
    let (short, long) = if before.len() <= after.len() { (&before, &after) } else { (&after, &before) };
    let rest = long.strip_prefix(short.as_slice()).ok_or(Differ::Content)?;
    if rest.len() <= padding && rest.iter().all(|b| *b == 0) {
        Ok(())
    } else {
        Err(Differ::Content)
    }
}

fn le32(b: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?)).ok()
}

fn le64(b: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?)).ok()
}

fn put(b: &mut [u8], at: usize, new: &[u8]) -> Option<()> {
    b.get_mut(at..at.checked_add(new.len())?)?.copy_from_slice(new);
    Some(())
}

/// Length of the DER sequence at the beginning of `b`, with its head.
fn sequence(b: &[u8]) -> Option<usize> {
    let (0x30, first) = (*b.first()?, *b.get(1)?) else { return None };
    let more = usize::from(first).checked_sub(0x80);
    let (head, length) = match more {
        None => (2, usize::from(first)),
        Some(n @ 1..=4) => (2 + n, b.get(2..2 + n)?.iter().fold(0, |l, b| l << 8 | usize::from(*b))),
        Some(_) => return None,
    };
    head.checked_add(length).filter(|n| *n <= b.len())
}

/// Whether this is one DER sequence, as a signature of Windows is, and at most `padding` zeros behind it.
pub(super) fn is_signature(b: &[u8], padding: usize) -> bool {
    let rest = sequence(b).and_then(|n| b.get(n..));
    rest.is_some_and(|r| r.len() <= padding && r.iter().all(|b| *b == 0))
}

/// The certificate table has one entry (`WIN_CERTIFICATE`, revision 2, PKCS #7) and nothing else in it.
fn one_certificate(table: &[u8]) -> Option<()> {
    let length = le32(table, 0)?;
    let good = le32(table, 4)? == 0x0002_0200
        && length.checked_next_multiple_of(8)? == table.len()
        && is_signature(table.get(8..)?, 7);
    good.then_some(())
}

/// A Windows program without its signature.
fn pe(b: &[u8]) -> Result<Vec<u8>, Differ> {
    let look = || {
        let optional = le32(b, 0x3c)?.checked_add(24)?;
        // 32-bit programs have their directories elsewhere; we make none.
        if le32(b, optional - 24)? != 0x4550 || le32(b, optional)? & 0xffff != 0x20b || le32(b, optional + 108)? <= 4 {
            return None;
        }
        let entry = optional + 144;
        let (at, size) = (le32(b, entry)?, le32(b, entry + 4)?);
        let end = match (at, size) {
            (0, 0) => b.len(),
            _ if at > entry && at.checked_add(size)? == b.len() => {
                one_certificate(b.get(at..)?)?;
                at
            }
            _ => return None,
        };
        let mut out = b.get(..end)?.to_vec();
        put(&mut out, optional + 64, &[0; 4])?;
        put(&mut out, entry, &[0; 8])?;
        Some(out)
    };
    look().ok_or_else(|| Differ::Unknown("not a 64-bit Windows program with one signature at the end".into()))
}

/// The parts that the signature of a macOS program may have: the number of the part, what it begins with.
///
/// Not among them are the entitlements (5, and 7 in DER), which are inside the signature and could switch off
/// protections of the system: our programs need none, so none is approved. Nor are limits for the start (8 to
/// 11), which we do not set.
const SIGNATURE_PARTS: [(std::ops::RangeInclusive<usize>, u32); 4] = [
    // Digests of the program, also with other algorithms.
    (0..=0, 0xfade_0c02),
    (0x1000..=0x1004, 0xfade_0c02),
    // What it asks of itself.
    (2..=2, 0xfade_0c01),
    // The signature with its certificates.
    (0x10000..=0x10000, 0xfade_0b01),
];

/// Whether a macOS signature has known parts only, one behind the other, and zeros behind them. Before a part
/// up to 7 zeros may stand, since some linkers begin it at a multiple of 8.
fn known_parts(b: &[u8]) -> Option<()> {
    let be32 = |at: usize| Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?));
    let size = |at: usize| usize::try_from(be32(at)?).ok();
    let (length, count) = (size(4)?, size(8)?);
    if be32(0)? != 0xfade_0cc0 || !(1..=16).contains(&count) || b.get(length..)?.iter().any(|b| *b != 0) {
        return None;
    }
    let mut end = 12 + count * 8;
    for i in 0..count {
        let (part, at) = (size(12 + i * 8)?, size(16 + i * 8)?);
        let magic = SIGNATURE_PARTS.iter().find(|(parts, _)| parts.contains(&part))?.1;
        let gap = b.get(end..at)?;
        if gap.len() > 7 || gap.iter().any(|b| *b != 0) || be32(at)? != magic || size(at + 4)? < 8 {
            return None;
        }
        end = at.checked_add(size(at + 4)?)?;
    }
    (end == length).then_some(())
}

/// The parts of a macOS signature as it lists them, for the message that refuses it.
fn parts_of(b: &[u8]) -> String {
    let be32 = |at: usize| b.get(at..at + 4).and_then(|w| w.try_into().ok()).map_or(0, u32::from_be_bytes);
    let mut out = format!("signature {:x} of {} bytes in {}:", be32(0), be32(4), b.len());
    for i in 0..usize::try_from(be32(8)).unwrap_or(0).min(16) {
        let (part, at) = (be32(12 + i * 8), be32(16 + i * 8));
        let place = usize::try_from(at).unwrap_or(0).min(b.len());
        out.push_str(&format!(" part {part:x} at {at} is {:x} of {} bytes;", be32(place), be32(place + 4)));
    }
    out
}

/// Refuses a macOS program with a signature that has other parts than ours, such as entitlements.
pub fn check_macos_signature(program: &[u8]) -> Result<(), Differ> {
    macho(program).map(drop)
}

/// A macOS program without its signature.
fn macho(b: &[u8]) -> Result<Vec<u8>, Differ> {
    const SEGMENT: usize = 0x19;
    const SIGNATURE: usize = 0x1d;
    let mut parts = String::new();
    let mut look = || {
        let (count, size) = (le32(b, 16)?, le32(b, 20)?);
        let (mut at, mut signature, mut linkedit) = (32_usize, None, None);
        for i in 0..count {
            let (command, length) = (le32(b, at)?, le32(b, at + 4)?);
            if length < 8 {
                return None;
            }
            match command {
                // The signature is the last command, so that none moves without it.
                SIGNATURE if i + 1 == count && length == 16 => signature = Some(at),
                SIGNATURE => return None,
                SEGMENT if b.get(at + 8..at + 24)? == b"__LINKEDIT\0\0\0\0\0\0" => linkedit = Some(at),
                _ => {}
            }
            at = at.checked_add(length)?;
        }
        let linkedit = linkedit?;
        // `__LINKEDIT` is the end of the file, and the signature its end.
        if at != size.checked_add(32)? || le64(b, linkedit + 40)?.checked_add(le64(b, linkedit + 48)?)? != b.len() {
            return None;
        }
        // In memory it is as long as in the file, up to the end of a page.
        if le64(b, linkedit + 32)?.checked_sub(le64(b, linkedit + 48)?)? >= 0x4000 {
            return None;
        }
        let end = match signature {
            Some(s) if le32(b, s + 8)?.checked_add(le32(b, s + 12)?)? == b.len() => {
                let signature = b.get(le32(b, s + 8)?..)?;
                if known_parts(signature).is_none() {
                    parts = format!(": {}", parts_of(signature));
                    return None;
                }
                le32(b, s + 8)?
            }
            Some(_) => return None,
            None => b.len(),
        };
        if end < at {
            return None;
        }
        let mut out = b.get(..end)?.to_vec();
        put(&mut out, linkedit + 32, &[0; 8])?;
        put(&mut out, linkedit + 48, &[0; 8])?;
        if let Some(s) = signature {
            put(&mut out, s, &[0; 16])?;
            put(&mut out, 16, &u32::try_from(count - 1).ok()?.to_le_bytes())?;
            put(&mut out, 20, &u32::try_from(size - 16).ok()?.to_le_bytes())?;
        }
        Some(out)
    };
    let found = look();
    found.ok_or_else(|| {
        Differ::Unknown(format!(
            "not a 64-bit macOS program with its signature at the end and only known parts in it{parts}"
        ))
    })
}

/// Tags of the signature header with a signature of the packaging key: DSA and EdDSA, RSA. Not 278, where rpm 6
/// has one: rpm 4 does not look at it, so it could hold anything. It comes in when the check runs with rpm 6.
const RPM_SIGNATURES: [u32; 2] = [267, 268];
/// Most bytes of one such signature.
const RPM_SIGNATURE_BYTES: usize = 16 * 1024;

/// What the signature header of an `.rpm` says beside signatures: its tags with their values in order. Every
/// byte of `header` (index entries, then `store`) belongs to a tag, to the mark of the region, or is zero.
fn rpm_tags(index: &[u8], store: &[u8]) -> Option<Vec<u8>> {
    let be32 = |b: &[u8], at: usize| Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?));
    let (mut out, mut places, mut last) = (Vec::new(), Vec::new(), None);
    for e in index.chunks_exact(16) {
        let (tag, kind) = (be32(e, 0)?, be32(e, 4)?);
        let (at, count) = (usize::try_from(be32(e, 8)?).ok()?, usize::try_from(be32(e, 12)?).ok()?);
        let rest = store.get(at..)?;
        let length = match kind {
            1 | 2 | 7 => count,
            3 => count.checked_mul(2)?,
            4 => count.checked_mul(4)?,
            5 => count.checked_mul(8)?,
            // Texts, each with a zero at its end.
            6 | 8 if (1..=16).contains(&count) => {
                rest.iter().enumerate().filter(|(_, b)| **b == 0).nth(count - 1)?.0 + 1
            }
            _ => return None,
        };
        let value = rest.get(..length)?;
        places.push((at, length));
        // Each tag once, in order.
        if length == 0 || last.is_some_and(|l| l >= tag) {
            return None;
        }
        last = Some(tag);
        if tag == 62 {
            // The region is the whole header: an entry with the length of the index, counted back.
            let whole = u32::try_from(index.len()).ok()?.wrapping_neg();
            if value != [62, 7, whole, 16].map(u32::to_be_bytes).concat() {
                return None;
            }
        } else if RPM_SIGNATURES.contains(&tag) {
            if kind != 7 || length > RPM_SIGNATURE_BYTES {
                return None;
            }
        } else {
            for n in [tag, kind, u32::try_from(length).ok()?] {
                out.extend(n.to_be_bytes());
            }
            out.extend(value);
        }
    }
    places.sort_unstable();
    let mut end = 0;
    for (at, length) in places {
        let gap = store.get(end..at)?;
        if gap.len() > 7 || gap.iter().any(|b| *b != 0) {
            return None;
        }
        end = at + length;
    }
    (end == store.len()).then_some(out)
}

/// An `.rpm` without its signatures.
fn rpm(b: &[u8]) -> Result<Vec<u8>, Differ> {
    const LEAD: usize = 96;
    /// A header begins with this; four reserved bytes follow.
    const HEADER: [u8; 8] = [0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0];
    let look = || {
        let be32 = |at: usize| usize::try_from(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?)).ok();
        if b.get(LEAD..LEAD + 8)? != HEADER {
            return None;
        }
        let store = (LEAD + 16).checked_add(be32(LEAD + 8)?.checked_mul(16)?)?;
        let end = store.checked_add(be32(LEAD + 12)?)?;
        let main = end.checked_next_multiple_of(8)?;
        if b.get(main..main.checked_add(8)?)? != HEADER || b.get(end..main)?.iter().any(|b| *b != 0) {
            return None;
        }
        let tags = rpm_tags(b.get(LEAD + 16..store)?, b.get(store..end)?)?;
        Some([b.get(..LEAD)?, &u32::try_from(tags.len()).ok()?.to_be_bytes(), &tags, b.get(main..)?].concat())
    };
    look().ok_or_else(|| Differ::Unknown("not an .rpm of format 3 or 4 with known signatures only".into()))
}

/// `rel same`: exit 0 when nothing but a signature differs, 1 when more does, 2 when a file cannot be read.
pub fn cli(args: &[String]) -> ExitCode {
    let [before, after] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match (std::fs::read(before), std::fs::read(after)) {
        (Ok(b), Ok(a)) => match compare(after, &b, &a) {
            Ok(()) => {
                println!("{after}: {}", if a == b { "the same file" } else { "the same but for signatures" });
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{after}: {e}");
                ExitCode::from(1)
            }
        },
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("rel same: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn at(b: &mut [u8], place: usize, new: &[u8]) {
        b[place..place + new.len()].copy_from_slice(new);
    }

    /// A Windows program of `size` bytes, and the same with a certificate table.
    pub fn windows(size: usize) -> (Vec<u8>, Vec<u8>) {
        let mut b: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        at(&mut b, 0, b"MZ");
        at(&mut b, 0x3c, &0x80_u32.to_le_bytes());
        at(&mut b, 0x80, b"PE\0\0");
        at(&mut b, 0x98, &[0x0b, 0x02]);
        at(&mut b, 0x98 + 108, &16_u32.to_le_bytes());
        at(&mut b, 0x98 + 144, &[0; 8]);
        let mut signed = b.clone();
        signed.resize(size.next_multiple_of(8), 0);
        let table = signed.len() as u32;
        signed.extend([24, 0, 0, 0, 0, 2, 2, 0, 0x30, 14]);
        signed.extend([0x5a; 14]);
        at(&mut signed, 0x98 + 64, &[1, 2, 3, 4]);
        at(&mut signed, 0x98 + 144, &[table.to_le_bytes(), 24_u32.to_le_bytes()].concat());
        (b, signed)
    }

    /// A macOS signature of `length` bytes with these parts; the last one takes what the others leave.
    fn mac_signature(length: usize, parts: &[(u32, u32)]) -> Vec<u8> {
        let head = 12 + parts.len() * 8;
        let mut b = [0xfade_0cc0, length as u32, parts.len() as u32].map(u32::to_be_bytes).concat();
        for (i, (part, _)) in parts.iter().enumerate() {
            b.extend([*part, (head + i * 8) as u32].map(u32::to_be_bytes).concat());
        }
        for (i, (_, magic)) in parts.iter().enumerate() {
            let size = if i + 1 == parts.len() { length - head - i * 8 } else { 8 };
            b.extend([*magic, size as u32].map(u32::to_be_bytes).concat());
        }
        b.resize(length, 0xfa);
        b
    }

    /// A macOS program without a signature, and with one of `length` bytes.
    pub fn mac(length: usize) -> (Vec<u8>, Vec<u8>) {
        mac_with(&mac_signature(length, &[(0, 0xfade_0c02)]))
    }

    fn mac_with(signature: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let length = signature.len();
        let mut b = vec![0_u8; 0x205];
        (0x100..0x205).for_each(|i| b[i] = (i % 251) as u8);
        at(&mut b, 0, &MACHO_64);
        at(&mut b, 16, &1_u32.to_le_bytes());
        at(&mut b, 20, &72_u32.to_le_bytes());
        at(&mut b, 32, &[0x19, 0, 0, 0, 72, 0, 0, 0]);
        at(&mut b, 40, b"__LINKEDIT");
        at(&mut b, 32 + 40, &0x200_u64.to_le_bytes());
        at(&mut b, 32 + 32, &0x1000_u64.to_le_bytes());
        at(&mut b, 32 + 48, &5_u64.to_le_bytes());
        let mut signed = b.clone();
        signed.resize(0x210, 0);
        signed.extend(signature);
        at(&mut signed, 16, &2_u32.to_le_bytes());
        at(&mut signed, 20, &88_u32.to_le_bytes());
        at(&mut signed, 32 + 32, &0x4000_u64.to_le_bytes());
        at(&mut signed, 32 + 48, &(0x10 + length as u64).to_le_bytes());
        let command = [0x1d, 16, 0x210, length as u32].map(u32::to_le_bytes).concat();
        at(&mut signed, 104, &command);
        (b, signed)
    }

    /// An `.rpm` with these tags in its signature header: number, type, count, value.
    fn package_with(tags: &[(u32, u32, u32, &[u8])]) -> Vec<u8> {
        let count = tags.len() as u32 + 1;
        let (mut index, mut store) = (Vec::new(), Vec::new());
        for (tag, kind, n, value) in tags {
            index.extend([*tag, *kind, store.len() as u32, *n].map(u32::to_be_bytes).concat());
            store.extend(*value);
        }
        let region = [62, 7, store.len() as u32, 16].map(u32::to_be_bytes).concat();
        store.extend([62, 7, (count * 16).wrapping_neg(), 16].map(u32::to_be_bytes).concat());
        let head = |count: u32, size: usize| {
            [&[0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0][..], &count.to_be_bytes(), &(size as u32).to_be_bytes()].concat()
        };
        let mut b = vec![3; 96];
        at(&mut b, 0, &RPM);
        b.extend([head(count, store.len()), region, index, store].concat());
        b.resize(b.len().next_multiple_of(8), 0);
        b.extend(head(1, 20));
        b.extend([9; 86]);
        b
    }

    const DIGEST: (u32, u32, u32, &[u8]) = (273, 6, 1, b"digest\0");
    const SIZE: (u32, u32, u32, &[u8]) = (1000, 4, 1, &[0, 0, 0, 86]);

    fn package(signature: &[u8]) -> Vec<u8> {
        package_with(&[(268, 7, signature.len() as u32, signature), DIGEST, SIZE])
    }

    /// Bytes that a signature may change, by comparing every single change.
    fn free(before: &[u8], signed: &[u8]) -> Vec<usize> {
        assert_eq!(but_for_signature(before, signed), Ok(()));
        assert_eq!(but_for_signature(signed, before), Ok(()));
        let changed = |i: &usize| {
            let mut b = signed.to_vec();
            b[*i] ^= 0x41;
            but_for_signature(before, &b).is_ok()
        };
        (0..signed.len()).filter(changed).collect()
    }

    #[test]
    fn only_the_places_of_a_windows_signature_are_free() {
        for size in [0x200, 0x203] {
            let (b, signed) = windows(size);
            let table = size.next_multiple_of(8);
            let want: Vec<usize> = (0x98 + 64..0x98 + 68).chain(table + 10..signed.len()).collect();
            assert_eq!(free(&b, &signed), want);
            // Something behind the table, or a table that is not at the end.
            assert!(but_for_signature(&b, &[&signed[..], b"more"].concat()).is_err());
            // Something in the table: behind the signature, behind its entry, a second entry.
            let with = |length: u32, more: &[u8]| {
                let mut s = [&signed[..], more].concat();
                at(&mut s, table, &length.to_le_bytes());
                let size = (s.len() - table) as u32;
                at(&mut s, 0x98 + 148, &size.to_le_bytes());
                but_for_signature(&b, &s)
            };
            assert_eq!(with(24, b""), Ok(()));
            assert!(with(32, &[0; 8]).is_err());
            assert!(with(24, &[0; 8]).is_err());
            assert!(with(32, b"\0\0\0more\0").is_err());
            assert!(with(24, &signed[table..]).is_err());
        }
    }

    #[test]
    fn a_signature_of_windows_is_one_sequence() {
        assert!(is_signature(&[0x30, 0], 0));
        assert!(is_signature(&[0x30, 0x81, 2, 7, 7, 0], 1));
        assert!(is_signature(&[&[0x30, 0x82, 1, 0][..], &[7; 256]].concat(), 0));
        for bad in [&[][..], &[0x30], &[0x31, 0], &[0x30, 1], &[0x30, 0x80, 0, 0], &[0x30, 0x85, 0, 0, 0, 0, 0]] {
            assert!(!is_signature(bad, 7), "{bad:x?}");
        }
        assert!(!is_signature(&[0x30, 0, 0, 0], 1));
        assert!(!is_signature(&[0x30, 0, 1], 7));
    }

    /// Entitlements are in the signature: `disable-library-validation` there would switch off a protection.
    #[test]
    fn a_macos_signature_has_no_entitlements() {
        let program = (0, 0xfade_0c02);
        let of = |signature: &[u8]| {
            let (b, signed) = mac_with(signature);
            assert_eq!(but_for_signature(&b, &signed).is_ok(), check_macos_signature(&signed).is_ok());
            check_macos_signature(&signed).is_ok()
        };
        let usual = mac_signature(200, &[program, (2, 0xfade_0c01), (0x1000, 0xfade_0c02), (0x10000, 0xfade_0b01)]);
        assert!(of(&usual));
        // `codesign` leaves room behind it.
        assert!(of(&[&usual[..], &[0; 40]].concat()));
        assert!(!of(&[&usual[..], &[0; 40], &[1]].concat()));
        for part in [(5, 0xfade_7171), (7, 0xfade_7172), (8, 0xfade_8181), (3, 0xfade_0c02), (2, 0xfade_7171)] {
            assert!(!of(&mac_signature(200, &[program, part])), "{part:x?}");
        }
        // As a linker writes it: the first part begins at 24 and not at 20.
        let mut linked = mac_signature(200, &[program]);
        at(&mut linked, 16, &24_u32.to_be_bytes());
        linked.splice(20..20, [0; 4]);
        linked.truncate(200);
        at(&mut linked, 28, &176_u32.to_be_bytes());
        assert!(of(&linked));
        linked[21] = 1;
        assert!(!of(&linked));
        // A gap between two parts, and nothing at all.
        let mut gap = usual.clone();
        at(&mut gap, 12 + 8 + 4, &(44_u32 + 9).to_be_bytes());
        assert!(!of(&gap));
        assert!(!of(&[0; 40]));
    }

    #[test]
    fn only_the_places_of_a_macos_signature_are_free() {
        let (b, signed) = mac(64);
        // The size in memory of `__LINKEDIT` within its page, and the signature itself.
        let want: Vec<usize> = [64, 65].into_iter().chain(0x210 + 28..signed.len()).collect();
        assert_eq!(free(&b, &signed), want);
        // Signed ad hoc by the linker before, and with a longer signature after.
        assert_eq!(but_for_signature(&signed, &mac(200).1), Ok(()));
        assert!(but_for_signature(&b, &[&signed[..], b"more"].concat()).is_err());
    }

    #[test]
    fn only_the_signature_in_an_rpm_is_free() {
        let (b, signed) = (package_with(&[DIGEST, SIZE]), package(&[7; 40]));
        // Behind the lead, the head and four entries.
        let store = 96 + 16 + 4 * 16;
        assert_eq!(free(&b, &signed), (store..store + 40).collect::<Vec<_>>());
        // Signed before, and with a longer signature after.
        assert_eq!(but_for_signature(&signed, &package(&[7; 300])), Ok(()));
        let refused = |tags: &[(u32, u32, u32, &[u8])]| but_for_signature(&b, &package_with(tags)).is_err();
        let much = vec![7; 1 << 20];
        for tags in [
            // A tag that nobody knows, also one with much in it; and as a signature.
            &[DIGEST, SIZE, (4242, 7, 4, &[1; 4][..])][..],
            &[DIGEST, SIZE, (4242, 7, 1 << 20, &much)],
            &[(268, 7, 1 << 20, &much), DIGEST, SIZE],
            // Without the digest, with another one, or twice; reserved room; a type that is none.
            &[SIZE],
            &[(273, 6, 1, b"diges7\0"), SIZE],
            &[DIGEST, DIGEST, SIZE],
            &[(278, 8, 1, b"text\0"), SIZE],
            &[DIGEST, (278, 8, 1, b"text\0"), SIZE],
            &[DIGEST, SIZE, (1008, 7, 4, &[0; 4])],
            &[(268, 0, 4, &[1; 4]), DIGEST, SIZE],
            // Zeros between two values are padding, but not many, and nothing else is.
            &[(268, 7, 4, &[1, 1, 1, 1, 9]), DIGEST, SIZE],
            &[(268, 7, 4, &[1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0]), DIGEST, SIZE],
        ] {
            assert!(refused(tags), "{:?}", tags.iter().map(|t| (t.0, t.2)).collect::<Vec<_>>());
        }
        assert!(!refused(&[(268, 7, 4, &[1, 1, 1, 1, 0, 0]), DIGEST, SIZE]));
    }

    #[test]
    fn other_files_are_the_same_or_not() {
        assert_eq!(but_for_signature(b"abc", b"abc"), Ok(()));
        assert_eq!(but_for_signature(b"abc", b"abd"), Err(Differ::Content));
        assert_eq!(but_for_signature(b"", b"abc"), Err(Differ::Content));
        assert_eq!(but_for_signature(&windows(0x200).0, &mac(64).0), Err(Differ::Content));
        assert!(matches!(but_for_signature(b"MZ12", b"MZ13"), Err(Differ::Unknown(_))));
    }

    /// Cut anywhere, a file is refused, never more.
    #[test]
    fn cut_files_do_no_harm() {
        for (b, signed) in [windows(0x203), mac(64), (package(&[7; 8]), package(&[7; 300]))] {
            for n in 0..signed.len() {
                assert!(but_for_signature(&b, &signed[..n]).is_err() || signed[..n] == b[..], "{n}");
            }
        }
    }
}
