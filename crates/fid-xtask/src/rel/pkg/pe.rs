//! What a Windows program file says about itself: the libraries it needs, and whether it is signed.
//!
//! **Libraries.** A program built with the defaults of the MSVC toolchain needs `VCRUNTIME140.dll`, which Windows
//! does not have: it comes with other software, so the program starts on the computers of developers
//! and not on a new one. The packages carry no libraries, so such a program is refused; build it with
//! `-C target-feature=+crt-static`.
//!
//! **Signature.** Authenticode writes into the program, and the install manifest holds the digest of the
//! program as it was packaged. So the programs are signed first and packaged then; the other way round
//! `fid doctor --check-install` calls every one modified. With `--require-signed yes` the package build
//! refuses a program that carries no signature. It sees that one is there, not that it is valid: that is
//! for the tools of Windows (`ECO.REL.SIGN.OSSIGN`).

/// Beginnings of the names of libraries that are part of a compiler and not of Windows.
const NOT_WINDOWS: [&str; 8] =
    ["vcruntime", "msvcp", "msvcr1", "concrt", "vcomp", "libgcc", "libstdc++", "libwinpthread"];
/// Most libraries read from one table.
const MAX_LIBRARIES: usize = 1024;

/// Refuses a Windows program that needs a library Windows does not have. Other files pass.
pub fn check(program: &[u8]) -> Result<(), String> {
    if !program.starts_with(b"MZ") {
        return Ok(());
    }
    let names = libraries(program).ok_or("its import table cannot be read")?;
    let foreign = |n: &&String| NOT_WINDOWS.iter().any(|p| n.to_ascii_lowercase().starts_with(p));
    match names.iter().find(foreign) {
        Some(n) => Err(format!("needs {n}, which is not part of Windows; build with -C target-feature=+crt-static")),
        None => Ok(()),
    }
}

/// Whether an Authenticode signature is attached: a `WIN_CERTIFICATE` of type PKCS #7 in the
/// certificate table, which lies outside the sections at a place in the file.
pub fn is_signed(b: &[u8]) -> bool {
    let look = || {
        let array = |at: usize| b.get(at..at.checked_add(4)?)?.try_into().ok();
        let le32 = |at: usize| Some(u32::from_le_bytes(array(at)?) as usize);
        let optional = le32(0x3c)?.checked_add(24)?;
        if le32(optional - 24)? != 0x4550 || le32(optional)? & 0xffff != 0x20b || le32(optional + 108)? <= 4 {
            return None;
        }
        let (at, size) = (le32(optional + 144)?, le32(optional + 148)?);
        let own = le32(at)?;
        let whole = at.checked_add(size)? <= b.len() && own <= size;
        // Longer than its header of 8 bytes; then revision (any) and type 2.
        Some(at > 0 && own > 8 && whole && le32(at.checked_add(4)?)? >> 16 == 2)
    };
    b.starts_with(b"MZ") && look().unwrap_or(false)
}

/// The names in the import and delay-import tables of a 64-bit PE file; `None` if it is malformed.
fn libraries(b: &[u8]) -> Option<Vec<String>> {
    let array = |at: usize| b.get(at..at.checked_add(4)?)?.try_into().ok();
    let le32 = |at: usize| Some(u32::from_le_bytes(array(at)?) as usize);
    let le16 = |at: usize| Some(le32(at)? & 0xffff);
    let pe = le32(0x3c)?;
    let optional = pe.checked_add(24)?;
    if le32(pe)? != 0x4550 || le16(optional)? != 0x20b {
        return None;
    }
    let sections = optional.checked_add(le16(pe.checked_add(20)?)?)?;
    let count = le16(pe.checked_add(6)?)?;
    // Where an address of the loaded program is in the file.
    let offset = |address: usize| {
        (0..count).find_map(|i| {
            let s = sections.checked_add(i * 40)?;
            let (start, size, raw) = (le32(s + 12)?, le32(s + 16)?, le32(s + 20)?);
            address.checked_sub(start).filter(|d| *d < size)?.checked_add(raw)
        })
    };
    let directories = le32(optional.checked_add(108)?)?;
    let mut out = Vec::new();
    // (directory, size of a row, place of the name in it)
    for (directory, row, name) in [(1, 20, 12), (13, 32, 4)] {
        if directory >= directories {
            continue;
        }
        let table = le32(optional + 112 + directory * 8)?;
        if table == 0 {
            continue;
        }
        let mut at = offset(table)?;
        loop {
            let address = le32(at.checked_add(name)?)?;
            if address == 0 {
                break;
            }
            let text = b.get(offset(address)?..)?;
            let end = text.iter().take(260).position(|c| *c == 0)?;
            out.push(String::from_utf8_lossy(text.get(..end)?).into_owned());
            if out.len() > MAX_LIBRARIES {
                return None;
            }
            at = at.checked_add(row)?;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PE file with one section, which holds an import and a delay-import table.
    fn program(import: &str, delayed: &str) -> Vec<u8> {
        let mut b = vec![0u8; 0x600];
        let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
        let le = |v: u32| v.to_le_bytes();
        put(0, b"MZ");
        put(0x3c, &le(0x80));
        put(0x80, b"PE\0\0");
        put(0x86, &[1, 0]); // sections
        put(0x94, &[240, 0]); // size of the optional header
        put(0x98, &[0x0b, 0x02]);
        put(0x98 + 108, &le(16));
        put(0x98 + 112 + 8, &le(0x1000));
        put(0x98 + 112 + 13 * 8, &le(0x1100));
        let section = 0x98 + 240;
        put(section + 12, &le(0x1000));
        put(section + 16, &le(0x400));
        put(section + 20, &le(0x200));
        put(0x200 + 12, &le(0x1200));
        put(0x300 + 4, &le(0x1240));
        put(0x400, import.as_bytes());
        put(0x440, delayed.as_bytes());
        b
    }

    #[test]
    fn a_library_of_the_compiler_is_refused() {
        let b = program("KERNEL32.dll", "d3d12.dll");
        assert_eq!(libraries(&b), Some(vec!["KERNEL32.dll".to_string(), "d3d12.dll".to_string()]));
        assert_eq!(check(&b), Ok(()));
        for b in [program("VCRUNTIME140.dll", "d3d12.dll"), program("KERNEL32.dll", "msvcp140.dll")] {
            assert!(check(&b).is_err_and(|e| e.contains("not part of Windows")));
        }
        assert_eq!(check(b"#!/bin/sh\n"), Ok(()));
    }

    #[test]
    fn a_signature_is_seen() {
        let mut b = program("KERNEL32.dll", "d3d12.dll");
        assert!(!is_signed(&b));
        let at = b.len();
        b.extend([&16u32.to_le_bytes()[..], &[0, 2, 2, 0], &[0x30; 8]].concat());
        b[0x98 + 144..0x98 + 148].copy_from_slice(&(at as u32).to_le_bytes());
        b[0x98 + 148..0x98 + 152].copy_from_slice(&16u32.to_le_bytes());
        assert!(is_signed(&b) && check(&b).is_ok());
        assert!(!is_signed(&b[..b.len() - 1]), "cut off");
        b[at + 6] = 1;
        assert!(!is_signed(&b), "another type");
        assert!(!is_signed(b"#!/bin/sh\n") && !is_signed(b"MZ"));
    }

    /// Cut or changed anywhere, a file is refused or read, never more.
    #[test]
    fn malformed_files_do_no_harm() {
        let b = program("KERNEL32.dll", "d3d12.dll");
        for n in 0..b.len() {
            let _ = (check(&b[..n]), is_signed(&b[..n]));
            let mut changed = b.clone();
            changed[n] = 0xff;
            let _ = (libraries(&changed), is_signed(&changed));
        }
        assert!(check(&b[..0x90]).is_err());
    }
}
