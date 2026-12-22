//! Reproducible archives: tar, gzip, zip and Debian's `ar`. Entries are sorted by path, owned by
//! user and group 0 and carry one time.

use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc, GzBuilder};
use std::collections::BTreeMap;
use std::io::Write;

/// One entry of a package tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Dir,
    File {
        mode: u32,
        data: Vec<u8>,
    },
    /// A symbolic link and its target.
    Link(String),
}

impl Node {
    pub fn file(mode: u32, data: Vec<u8>) -> Node {
        Node::File { mode, data }
    }

    /// Permission bits.
    pub fn mode(&self) -> u32 {
        match self {
            Node::Dir => 0o755,
            Node::File { mode, .. } => *mode,
            Node::Link(_) => 0o777,
        }
    }

    /// File content; empty for the other kinds.
    pub fn data(&self) -> &[u8] {
        match self {
            Node::File { data, .. } => data,
            _ => &[],
        }
    }
}

/// Entries by relative `/`-separated path.
pub type Tree = BTreeMap<String, Node>;

/// Copies `tree` below `prefix`.
pub fn below(prefix: &str, tree: Tree) -> Tree {
    tree.into_iter().map(|(p, n)| (format!("{prefix}/{p}"), n)).collect()
}

/// Adds every missing parent folder.
pub fn with_folders(mut tree: Tree) -> Tree {
    let mut folders = Vec::new();
    for path in tree.keys() {
        folders.extend(path.match_indices('/').map(|(i, _)| path[..i].to_string()));
    }
    for f in folders {
        tree.entry(f).or_insert(Node::Dir);
    }
    tree
}

fn octal(field: &mut [u8], value: u64) -> Result<(), String> {
    let width = field.len().saturating_sub(1);
    let text = format!("{value:0width$o}");
    if text.len() != width {
        return Err(format!("{value} does not fit a tar field"));
    }
    field[..width].copy_from_slice(text.as_bytes());
    Ok(())
}

/// A POSIX ustar archive. `prefix` is put before every path (`./` for Debian).
pub fn tar(tree: &Tree, prefix: &str, time: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for (path, node) in tree {
        let mut name = format!("{prefix}{path}");
        if *node == Node::Dir {
            name.push('/');
        }
        let mut h = [0u8; 512];
        // Names over 100 bytes are split at a `/` into prefix (155) and name (100).
        let cut = if name.len() <= 100 {
            None
        } else {
            let at = name.match_indices('/').map(|(i, _)| i).find(|&i| i <= 155 && name.len() - i - 1 <= 100);
            Some(at.filter(|&i| i + 1 < name.len()).ok_or_else(|| format!("{name}: path too long for tar"))?)
        };
        let (dir, base) = cut.map_or(("", name.as_str()), |i| (&name[..i], &name[i + 1..]));
        h[..base.len()].copy_from_slice(base.as_bytes());
        h[345..345 + dir.len()].copy_from_slice(dir.as_bytes());
        octal(&mut h[100..108], u64::from(node.mode()))?;
        octal(&mut h[108..116], 0)?;
        octal(&mut h[116..124], 0)?;
        octal(&mut h[124..136], node.data().len() as u64)?;
        octal(&mut h[136..148], u64::from(time))?;
        h[148..156].fill(b' ');
        h[156] = match node {
            Node::File { .. } => b'0',
            Node::Link(_) => b'2',
            Node::Dir => b'5',
        };
        if let Node::Link(to) = node {
            if to.len() > 100 {
                return Err(format!("{name}: link target too long for tar"));
            }
            h[157..157 + to.len()].copy_from_slice(to.as_bytes());
        }
        h[257..265].copy_from_slice(b"ustar\x0000");
        h[265..269].copy_from_slice(b"root");
        h[297..301].copy_from_slice(b"root");
        let sum: u64 = h.iter().map(|&b| u64::from(b)).sum();
        octal(&mut h[148..155], sum)?;
        out.extend_from_slice(&h);
        out.extend_from_slice(node.data());
        out.resize(out.len().next_multiple_of(512), 0);
    }
    out.resize(out.len() + 1024, 0);
    Ok(out)
}

/// Gzip with the given time in its header.
pub fn gzip(data: &[u8], time: u32) -> Result<Vec<u8>, String> {
    let mut w = GzBuilder::new().mtime(time).write(Vec::new(), Compression::best());
    w.write_all(data).and_then(|()| w.finish()).map_err(|e| format!("gzip: {e}"))
}

/// A `.deb`'s outer archive.
pub fn ar(members: &[(&str, Vec<u8>)], time: u32) -> Vec<u8> {
    let mut out = b"!<arch>\n".to_vec();
    for (name, data) in members {
        out.extend_from_slice(
            format!("{name:<16}{time:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 100644, data.len()).as_bytes(),
        );
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(b'\n');
        }
    }
    out
}

/// A ZIP of the files of `tree`, deflated, without folders or links.
pub fn zip(tree: &Tree, time: u32) -> Result<Vec<u8>, String> {
    let (date, clock) = dos_time(time)?;
    let (mut out, mut central, mut count) = (Vec::new(), Vec::new(), 0u16);
    let size = |n: usize| u32::try_from(n).map_err(|_| "zip: 4 GiB or more".to_string());
    for (path, node) in tree {
        let Node::File { mode, data } = node else { return Err(format!("{path}: only files go into a zip")) };
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        let packed = enc.write_all(data).and_then(|()| enc.finish()).map_err(|e| format!("zip: {e}"))?;
        let mut crc = Crc::new();
        crc.update(data);
        // Version needed, flags (UTF-8 names), method, time, date, CRC, sizes, name and extra length.
        let mut common = Vec::new();
        for v in [20u16, 0x0800, 8, clock, date] {
            common.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc.sum(), size(packed.len())?, size(data.len())?] {
            common.extend_from_slice(&v.to_le_bytes());
        }
        let name_len = u16::try_from(path.len()).map_err(|_| format!("{path}: name too long"))?;
        common.extend_from_slice(&name_len.to_le_bytes());
        common.extend_from_slice(&0u16.to_le_bytes());

        let offset = size(out.len())?;
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&common);
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(&packed);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&0x0314u16.to_le_bytes()); // made on Unix, so `mode` counts
        central.extend_from_slice(&common);
        central.extend_from_slice(&[0; 6]); // comment length, disk, internal attributes
        central.extend_from_slice(&((0o100_000 | mode) << 16).to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(path.as_bytes());
        count = count.checked_add(1).filter(|&n| n < u16::MAX).ok_or("zip: too many files")?;
    }
    let start = size(out.len())?;
    let length = size(central.len())?;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    Ok(out)
}

/// MS-DOS date and time (UTC) of seconds since 1970.
fn dos_time(time: u32) -> Result<(u16, u16), String> {
    let (days, secs) = (i64::from(time / 86_400), time % 86_400);
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let date = u16::try_from(((year - 1980) << 9) | (month << 5) | day).map_err(|_| "zip: time before 1980")?;
    let clock = u16::try_from(((secs / 3_600) << 11) | ((secs % 3_600 / 60) << 5) | (secs % 60 / 2))
        .map_err(|e| e.to_string())?;
    Ok((date, clock))
}

/// Seconds since 1970 of an MS-DOS date and time, for the years that [`dos_time`] can write.
pub fn from_dos_time(date: u16, clock: u16) -> Option<u32> {
    let (date, clock) = (u32::from(date), u32::from(clock));
    let (year, month, day) = (1980 + (date >> 9), date >> 5 & 15, date & 31);
    if !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    // Days since 0000-03-01, as in `dos_time`.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1;
    let seconds = (clock >> 11) * 3_600 + (clock >> 5 & 63) * 60 + (clock & 31) * 2;
    days.checked_sub(719_468)?.checked_mul(86_400)?.checked_add(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dos_times() {
        // 2000-02-29 12:34:56
        assert_eq!(dos_time(951_827_696), Ok(((20 << 9) | (2 << 5) | 29, (12 << 11) | (34 << 5) | 28)));
        assert!(dos_time(0).is_err());
        for time in [951_827_696, 315_532_800, 1_790_000_002, 4_000_000_000] {
            assert_eq!(dos_time(time).map(|(d, c)| from_dos_time(d, c)), Ok(Some(time)));
        }
    }

    #[test]
    fn long_names_split_or_fail() {
        let one = |p: String| Tree::from([(p, Node::file(0o644, vec![1]))]);
        let ok = tar(&one(format!("{}/{}", "a".repeat(90), "b".repeat(60))), "", 0);
        assert!(ok.is_ok_and(|t| t[..60] == [b'b'; 60] && t[345..435] == [b'a'; 90]));
        assert!(tar(&one("c".repeat(101)), "", 0).is_err());
    }

    #[test]
    fn folders_come_before_their_files() {
        let t = with_folders(Tree::from([("a/b/c".to_string(), Node::Link("x".into()))]));
        assert_eq!(t.keys().map(String::as_str).collect::<Vec<_>>(), ["a", "a/b", "a/b/c"]);
    }
}
