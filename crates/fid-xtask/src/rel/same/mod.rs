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
//! - **`.rpm`**: the second of its four parts, the signature header (*V4 Package format*, rpm.org). The
//!   lead, the header and the payload have to be the same.
//!
//! **Packages** are made again from the signed programs, so more than an outer signature differs ([`compare`]):
//!
//! | Package | What has to be the same | What may differ |
//! |---|---|---|
//! | `.zip`, `.tar.gz` | paths, rights, links, every file; the archive has to be the one that our builder makes of its content | programs in their signature; `install-manifest.json` in the digests and sizes of those |
//! | `.msi` | every table and stream, every file | the same, and: its signature, the sizes and hashes in the tables `File` and `MsiFileHash`, which have to be those of its files, the package code and two times, the dates, attributes and checksums in its cabinet |
//! | `.rpm` | lead, header, payload | the signature header |
//! | `.dmg`, `.pkg` | **not proven**: these are refused | |
//!
//! An `.msi` with a byte outside its streams that is not zero is refused, unless the approved one has the same
//! at the same place among its small streams: the library of Windows leaves remains of its own tables there.
//!
//! What this does not look into is the signature itself: that it is good is for the tools of the system.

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
            _ if at > entry && at.checked_add(size)? == b.len() => at,
            _ => return None,
        };
        let mut out = b.get(..end)?.to_vec();
        put(&mut out, optional + 64, &[0; 4])?;
        put(&mut out, entry, &[0; 8])?;
        Some(out)
    };
    look().ok_or_else(|| Differ::Unknown("not a 64-bit Windows program with its signature at the end".into()))
}

/// A macOS program without its signature.
fn macho(b: &[u8]) -> Result<Vec<u8>, Differ> {
    const SEGMENT: usize = 0x19;
    const SIGNATURE: usize = 0x1d;
    let look = || {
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
            Some(s) if le32(b, s + 8)?.checked_add(le32(b, s + 12)?)? == b.len() => le32(b, s + 8)?,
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
    look().ok_or_else(|| Differ::Unknown("not a 64-bit macOS program with its signature at the end".into()))
}

/// An `.rpm` without its signature header.
fn rpm(b: &[u8]) -> Result<Vec<u8>, Differ> {
    const LEAD: usize = 96;
    let look = || {
        let be32 = |at: usize| usize::try_from(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?)).ok();
        if b.get(LEAD..LEAD + 4)? != [0x8e, 0xad, 0xe8, 0x01] {
            return None;
        }
        let length = be32(LEAD + 8)?.checked_mul(16)?.checked_add(be32(LEAD + 12)?)?.checked_add(16)?;
        let main = LEAD.checked_add(length.checked_next_multiple_of(8)?)?;
        if b.get(main..main.checked_add(4)?)? != [0x8e, 0xad, 0xe8, 0x01] {
            return None;
        }
        Some([b.get(..LEAD)?, b.get(main..)?].concat())
    };
    look().ok_or_else(|| Differ::Unknown("not an .rpm of format 3 or 4".into()))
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
        signed.extend([0x5a; 24]);
        at(&mut signed, 0x98 + 64, &[1, 2, 3, 4]);
        at(&mut signed, 0x98 + 144, &[table.to_le_bytes(), 24_u32.to_le_bytes()].concat());
        (b, signed)
    }

    /// A macOS program without a signature, and with one of `length` bytes.
    pub fn mac(length: usize) -> (Vec<u8>, Vec<u8>) {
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
        signed.extend(vec![0xfa; length]);
        at(&mut signed, 16, &2_u32.to_le_bytes());
        at(&mut signed, 20, &88_u32.to_le_bytes());
        at(&mut signed, 32 + 32, &0x4000_u64.to_le_bytes());
        at(&mut signed, 32 + 48, &(0x10 + length as u64).to_le_bytes());
        let command = [0x1d, 16, 0x210, length as u32].map(u32::to_le_bytes).concat();
        at(&mut signed, 104, &command);
        (b, signed)
    }

    /// An `.rpm` with a signature header of `size` bytes.
    fn package(size: usize) -> Vec<u8> {
        let header = |size: usize| {
            let mut h = vec![0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0, 0, 0, 0, 1];
            h.extend((size as u32).to_be_bytes());
            h.extend(vec![7; 16 + size]);
            h
        };
        let mut b = vec![3; 96];
        at(&mut b, 0, &RPM);
        b.extend(header(size));
        b.resize(b.len().next_multiple_of(8), 0);
        b.extend(header(20));
        b.extend([9; 50]);
        b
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
            let want: Vec<usize> = (0x98 + 64..0x98 + 68).chain(table..signed.len()).collect();
            assert_eq!(free(&b, &signed), want);
            // Something behind the table, or a table that is not at the end.
            assert!(but_for_signature(&b, &[&signed[..], b"more"].concat()).is_err());
        }
    }

    #[test]
    fn only_the_places_of_a_macos_signature_are_free() {
        let (b, signed) = mac(64);
        // The size in memory of `__LINKEDIT` within its page, and the signature itself.
        let want: Vec<usize> = [64, 65].into_iter().chain(0x210..signed.len()).collect();
        assert_eq!(free(&b, &signed), want);
        // Signed ad hoc by the linker before, and with a longer signature after.
        assert_eq!(but_for_signature(&signed, &mac(200).1), Ok(()));
        assert!(but_for_signature(&b, &[&signed[..], b"more"].concat()).is_err());
    }

    #[test]
    fn only_the_signature_header_of_an_rpm_is_free() {
        let (b, signed) = (package(8), package(300));
        assert_eq!(but_for_signature(&b, &signed), Ok(()));
        let (first, main) = (96, signed.len() - 50 - 52);
        for i in 0..signed.len() {
            let mut c = signed.clone();
            c[i] ^= 0x41;
            // Its beginning and sizes cannot change without the parts behind it moving.
            let free = i >= first + 4 && i < main && !(first + 8..first + 16).contains(&i);
            assert_eq!(but_for_signature(&b, &c).is_ok(), free, "{i}");
        }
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
        for (b, signed) in [windows(0x203), mac(64), (package(8), package(300))] {
            for n in 0..signed.len() {
                assert!(but_for_signature(&b, &signed[..n]).is_err() || signed[..n] == b[..], "{n}");
            }
        }
    }
}
