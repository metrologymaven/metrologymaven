//! Whether a package has the approved content, with programs that a system signed in place of the approved
//! ones. The packages are made again from the signed programs, so the outer file differs in its digests and
//! sizes too; see the table in [`super`].

use super::{but_for_signature, msi, Differ};
use crate::rel::pkg::archive::{self, Node, Tree};
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use flate2::read::{DeflateDecoder, GzDecoder};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

/// Largest package or file in it that is unpacked.
const MOST: u64 = 2 << 30;

/// Compares two packages of one name.
pub fn compare(name: &str, before: &[u8], after: &[u8]) -> Result<(), Differ> {
    if before == after {
        return Ok(());
    }
    let ends = |e: &str| name.ends_with(e);
    // The time in an archive is that of the commit, so it is the same as well.
    let archives = |(b, old): (Tree, u32), (a, new): (Tree, u32)| {
        if old != new {
            return Err(Differ::Content);
        }
        files(&b, &a)
    };
    if ends(".zip") {
        archives(unzip(before)?, unzip(after)?)
    } else if ends(".tar.gz") {
        archives(untar(before)?, untar(after)?)
    } else if ends(".msi") {
        installer(before, after)
    } else if ends(".dmg") || ends(".pkg") {
        Err(Differ::Unknown("the format cannot be read on every system".into()))
    } else {
        but_for_signature(before, after)
    }
}

/// The programs for Windows and macOS in a package: name in it, content.
pub fn programs(name: &str, package: &[u8]) -> Result<Vec<(String, Vec<u8>)>, Differ> {
    let of_tree = |t: Tree| t.into_iter().map(|(path, node)| (path, node.data().to_vec())).collect();
    let files: Vec<(String, Vec<u8>)> = if name.ends_with(".zip") {
        of_tree(unzip(package)?.0)
    } else if name.ends_with(".tar.gz") {
        of_tree(untar(package)?.0)
    } else if name.ends_with(".msi") {
        let cabinet = || {
            let mut streams = msi::read(package)?.streams;
            msi::cabinet(&streams.remove(&msi::stream_name("files.cab", false))?)
        };
        cabinet().ok_or_else(|| Differ::Unknown("not an .msi of `rel pkg-win`".into()))?
    } else {
        return Err(Differ::Unknown("the format cannot be read on every system".into()));
    };
    Ok(files.into_iter().filter(|(_, b)| super::is_program(b)).collect())
}

/// The same paths, kinds and rights; each file the same but for its signature, or a list of digests that
/// differs in those of such files.
fn files(before: &Tree, after: &Tree) -> Result<(), Differ> {
    let shape = |t: &Tree| -> Vec<(String, u32, Option<String>)> {
        let link = |n: &Node| if let Node::Link(to) = n { Some(to.clone()) } else { None };
        t.iter().map(|(p, n)| (p.clone(), n.mode() + if *n == Node::Dir { 1 << 16 } else { 0 }, link(n))).collect()
    };
    if shape(before) != shape(after) {
        return Err(Differ::Content);
    }
    contents(before.values().map(Node::data).zip(after.values().map(Node::data)).collect())
}

fn contents(pairs: Vec<(&[u8], &[u8])>) -> Result<(), Differ> {
    let (mut signed, mut rest) = (Vec::new(), Vec::new());
    for (b, a) in pairs {
        match but_for_signature(b, a) {
            Ok(()) if b != a => signed.push((b, a)),
            result => rest.push((b, a, result)),
        }
    }
    let hex = |b: &[u8]| digest_bytes(b).to_string().replace("sha256:", "");
    let changed: Vec<Signed> =
        signed.iter().map(|(b, a)| Signed { before: hex(b), after: hex(a), size: a.len() }).collect();
    if changed.is_empty() {
        return rest.into_iter().try_for_each(|(_, _, result)| result);
    }
    for (b, a, result) in rest {
        // Every list has the digests of the signed files, and nothing else is new in it.
        let Ok(mut wanted) = parse(b) else {
            result?;
            continue;
        };
        renew(&mut wanted, &changed);
        let new = parse(a).map_err(|_| Differ::Content)?;
        // As it was written by the same program: no other blanks or order either.
        if wanted != new || (a != b && to_canonical_bytes(&new).ok().as_deref() != Some(a)) {
            return Err(Differ::Content);
        }
    }
    Ok(())
}

/// A file that a system signed: its digests and its size now.
struct Signed {
    before: String,
    after: String,
    size: usize,
}

/// Puts the digests and sizes of the signed files where those of the approved ones are.
fn renew(v: &mut CValue, changed: &[Signed]) {
    match v {
        CValue::Arr(rows) => rows.iter_mut().for_each(|r| renew(r, changed)),
        CValue::Obj(o) => {
            o.values_mut().for_each(|v| renew(v, changed));
            let digest = o.get("sha256").and_then(|d| if let CValue::Str(s) = d { Some(s.clone()) } else { None });
            let Some(digest) = digest else { return };
            let Some(c) = changed.iter().find(|c| digest.ends_with(&c.before)) else { return };
            o.insert("sha256".into(), CValue::Str(digest.replace(&c.before, &c.after)));
            match o.get("size") {
                Some(CValue::Num(_)) => o.insert("size".into(), CValue::Num(c.size as f64)),
                Some(CValue::Str(_)) => o.insert("size".into(), CValue::Str(c.size.to_string())),
                _ => None,
            };
        }
        _ => {}
    }
}

fn read_all(r: impl Read) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let n = r.take(MOST).read_to_end(&mut out).ok()?;
    (u64::try_from(n).ok()? < MOST).then_some(out)
}

/// The files of a `.zip` and its time. It has to be what [`archive::zip`] makes of them, so nothing is in it that this
/// does not see.
fn unzip(b: &[u8]) -> Result<(Tree, u32), Differ> {
    let le16 = |at: usize| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?));
    let le32 = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let look = || {
        let (mut at, mut tree, mut stamp) = (0_usize, Tree::new(), (0, 0));
        let mut rights =
            b.len().checked_sub(22).and_then(|end| le32(end + 16)).and_then(|n| usize::try_from(n).ok())?;
        while b.get(at..at + 4)? == b"PK\x03\x04" {
            stamp = (le16(at + 10)?, le16(at + 12)?);
            let (packed, name) = (usize::try_from(le32(at + 18)?).ok()?, usize::from(le16(at + 26)?));
            let start = at + 30 + name;
            let path = String::from_utf8(b.get(at + 30..start)?.to_vec()).ok()?;
            let data = read_all(DeflateDecoder::new(b.get(start..start.checked_add(packed)?)?))?;
            at = start + packed;
            // The rights are in the list at the end, in the same order.
            let mode = le32(rights + 38)? >> 16 & 0o7777;
            rights += 46 + name;
            tree.insert(path, Node::file(mode, data));
        }
        Some((tree, archive::from_dos_time(stamp.1, stamp.0)?))
    };
    let (tree, time) = look().ok_or_else(|| Differ::Unknown("not a .zip of `rel pkg-win`".into()))?;
    match archive::zip(&tree, time) {
        Ok(again) if again == b => Ok((tree, time)),
        _ => Err(Differ::Unknown("the .zip is not as `rel pkg-win` writes one".into())),
    }
}

/// The files of a `.tar.gz` and its time. It has to be what [`archive::tar`] and [`archive::gzip`] make of them.
fn untar(b: &[u8]) -> Result<(Tree, u32), Differ> {
    let look = || {
        let time = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?);
        let tar = read_all(GzDecoder::new(b))?;
        let (mut at, mut tree) = (0, Tree::new());
        loop {
            let h = tar.get(at..at + 512)?;
            if h.iter().all(|x| *x == 0) {
                break;
            }
            let text = |from: usize, to: usize| {
                let f = h.get(from..to)?;
                String::from_utf8(f.iter().copied().take_while(|c| *c != 0).collect()).ok()
            };
            let number = |from: usize, to: usize| u32::from_str_radix(&text(from, to)?, 8).ok();
            let (dir, base) = (text(345, 500)?, text(0, 100)?);
            let path = if dir.is_empty() { base } else { format!("{dir}/{base}") };
            let length = usize::try_from(number(124, 136)?).ok()?;
            let data = tar.get(at + 512..at + 512 + length)?.to_vec();
            let node = match h.get(156)? {
                b'0' => Node::file(number(100, 108)?, data),
                b'2' => Node::Link(text(157, 257)?),
                b'5' => Node::Dir,
                _ => return None,
            };
            tree.insert(path.trim_end_matches('/').to_string(), node);
            at += 512 + length.next_multiple_of(512);
        }
        Some((tree, time))
    };
    let (tree, time) = look().ok_or_else(|| Differ::Unknown("not a .tar.gz of `rel pkg-mac`".into()))?;
    match archive::tar(&tree, "", time).and_then(|t| archive::gzip(&t, time)) {
        Ok(again) if again == b => Ok((tree, time)),
        _ => Err(Differ::Unknown("the .tar.gz is not as `rel pkg-mac` writes one".into())),
    }
}

/// Two `.msi`: the same streams, but for the signature, the files, their sizes and hashes in the tables, and
/// the code and times of the package.
fn installer(before: &[u8], after: &[u8]) -> Result<(), Differ> {
    let unknown = |why: &str| Differ::Unknown(format!("not an .msi of `rel pkg-win`: {why}"));
    let parts = |b: &[u8]| msi::read(b).ok_or_else(|| unknown("its streams cannot be read"));
    let (approved, made) = (parts(before)?, parts(after)?);
    made.hides_nothing_new(&approved).map_err(|why| unknown(&why))?;
    let (mut b, mut a) = (approved.streams, made.streams);
    for s in [&mut b, &mut a] {
        let mut signature = |name: &str| s.remove(&name.encode_utf16().collect::<Vec<_>>());
        // The second one is a digest that belongs to the first.
        let known = match (signature("\u{5}DigitalSignature"), signature("\u{5}MsiDigitalSignatureEx")) {
            (Some(s), None) => super::is_signature(&s, 0),
            (Some(s), Some(digest)) => super::is_signature(&s, 0) && digest.len() <= 64,
            (None, more) => more.is_none(),
        };
        if !known {
            return Err(unknown("something other than one signature is where that belongs"));
        }
    }
    let hash_name = msi::stream_name("MsiFileHash", true);
    if b.contains_key(&hash_name) != a.contains_key(&hash_name) {
        return Err(Differ::Content);
    }
    let mut take = |name: Vec<u16>| match (b.remove(&name), a.remove(&name)) {
        (Some(b), Some(a)) => Ok((b, a)),
        _ => Err(unknown("it lacks a stream")),
    };
    let cabinet = take(msi::stream_name("files.cab", false))?;
    let table = take(msi::stream_name("File", true))?;
    let hashes = take(hash_name).ok();
    let summary = take("\u{5}SummaryInformation".encode_utf16().collect())?;
    let pool = b.get(&msi::stream_name("_StringPool", true)).ok_or_else(|| unknown("it has no texts"))?;
    // Every other table and stream.
    if b != a {
        return Err(Differ::Content);
    }
    // References to more than 65535 texts are longer; our packages have a few hundred.
    if pool.get(3).is_none_or(|flags| flags & 0x80 != 0) {
        return Err(unknown("it has too many texts"));
    }
    summaries(&summary.0, &summary.1)?;

    let files = |cab: &[u8]| msi::cabinet(cab).ok_or_else(|| unknown("its cabinet cannot be read"));
    let (old, new) = (files(&cabinet.0)?, files(&cabinet.1)?);
    if old.iter().map(|f| &f.0).ne(new.iter().map(|f| &f.0)) {
        return Err(Differ::Content);
    }
    let (old_table, old_by_name) =
        file_table(&table.0, &old).ok_or_else(|| unknown("the table File does not fit the cabinet"))?;
    let (new_table, new_by_name) =
        file_table(&table.1, &new).ok_or_else(|| unknown("the table File does not fit the cabinet"))?;
    if old_table != new_table {
        return Err(Differ::Content);
    }
    if let Some((b, a)) = &hashes {
        // The same files have one, and each is right.
        let named = |t: &[u8], files: &ByName| hash_table(t, files).ok_or(Differ::Content);
        if named(b, &old_by_name)? != named(a, &new_by_name)? {
            return Err(Differ::Content);
        }
    }
    contents(old.iter().map(|f| f.1.as_slice()).zip(new.iter().map(|f| f.1.as_slice())).collect())
}

/// The files by the number of their name in the texts of the package.
type ByName<'a> = BTreeMap<[u8; 2], &'a [u8]>;

/// The table `MsiFileHash` without the hashes, which have to be those of the files. Column by column: File_,
/// Options (2 bytes each), HashPart1 to 4 (4 each).
fn hash_table(table: &[u8], files: &ByName) -> Option<Vec<u8>> {
    let rows = table.len() / 20;
    if table.len() != rows * 20 {
        return None;
    }
    for (i, name) in table.get(..rows * 2)?.chunks_exact(2).enumerate() {
        for (part, want) in msi::md5(files.get(name)?).iter().enumerate() {
            let at = rows * (4 + part * 4) + i * 4;
            // Numbers have their highest bit turned round.
            if table.get(at..at + 4)? != (want ^ 0x8000_0000).to_le_bytes() {
                return None;
            }
        }
    }
    Some(table.get(..rows * 4)?.to_vec())
}

/// The table `File` without the sizes, which have to be those of the files, and the files by name. It is stored column by column:
/// File, Component_, FileName (2 bytes each), FileSize (4), Version, Language, Attributes (2 each), and
/// Sequence, which has 2 bytes from WiX and 4 from wixl.
fn file_table<'a>(table: &[u8], files: &'a [(String, Vec<u8>)]) -> Option<(Vec<u8>, ByName<'a>)> {
    let rows = files.len();
    let wide = match table.len().checked_sub(rows * 16)? {
        n if n == rows * 2 => 2,
        n if n == rows * 4 => 4,
        _ => return None,
    };
    // Numbers have their highest bit turned round.
    let number = |b: &[u8]| match *b {
        [a, b] => Some(u32::from(u16::from_le_bytes([a, b]) ^ 0x8000)),
        [a, b, c, d] => Some(u32::from_le_bytes([a, b, c, d]) ^ 0x8000_0000),
        _ => None,
    };
    let sizes = table.get(rows * 6..rows * 10)?;
    let order = table.get(rows * 16..)?;
    let names = table.get(..rows * 2)?.chunks_exact(2);
    let (mut seen, mut by_name) = (BTreeSet::new(), ByName::new());
    for ((size, place), name) in sizes.chunks_exact(4).zip(order.chunks_exact(wide)).zip(names) {
        let place = usize::try_from(number(place)?).ok()?;
        let (_, data) = files.get(place.checked_sub(1)?)?;
        if usize::try_from(number(size)?).ok()? != data.len() || !seen.insert(place) {
            return None;
        }
        by_name.insert(name.try_into().ok()?, data);
    }
    Some(([table.get(..rows * 6)?, table.get(rows * 10..)?].concat(), by_name))
}

/// The summaries of two `.msi` differ in the package code and the times only (*\[MS-OLEPS\]*).
fn summaries(before: &[u8], after: &[u8]) -> Result<(), Differ> {
    /// Revision number (the package code), created, last saved.
    const FREE: [u32; 3] = [9, 12, 13];
    let blank = |b: &[u8]| {
        let le32 = |at: usize| Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?));
        let section = usize::try_from(le32(44)?).ok()?;
        let count = usize::try_from(le32(section.checked_add(4)?)?).ok()?;
        let mut out = b.to_vec();
        for i in 0..count.min(64) {
            let row = section + 8 + i * 8;
            if !FREE.contains(&le32(row)?) {
                continue;
            }
            let at = section.checked_add(usize::try_from(le32(row + 4)?).ok()?)?;
            let length = match le32(at)? {
                // A text with its length, and a time.
                30 => 4 + usize::try_from(le32(at + 4)?).ok()?,
                64 => 8,
                _ => return None,
            };
            out.get_mut(at + 4..at.checked_add(4 + length)?)?.fill(0);
        }
        Some(out)
    };
    match (blank(before), blank(after)) {
        (Some(b), Some(a)) if b == a => Ok(()),
        (Some(_), Some(_)) => Err(Differ::Content),
        _ => Err(Differ::Unknown("the summary of the .msi cannot be read".into())),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::super::tests::{mac, windows};
    use super::msi::Compound;
    use super::*;

    const TIME: u32 = 1_790_000_002;

    /// The content of a package with this program, and the list of its files.
    fn tree(program: &[u8], list_of: &[u8]) -> Tree {
        let digest = digest_bytes(list_of).to_string().replace("sha256:", "");
        let list = format!(r#"{{"files":[{{"path":"bin/p","sha256":"{digest}","size":"{}"}}]}}"#, list_of.len());
        Tree::from([
            ("p/bin/p".to_string(), Node::file(0o755, program.to_vec())),
            ("p/docs/a.txt".to_string(), Node::file(0o644, b"text".to_vec())),
            ("p/install-manifest.json".to_string(), Node::file(0o644, list.into_bytes())),
        ])
    }

    fn tar_gz(t: &Tree) -> Vec<u8> {
        archive::gzip(&archive::tar(t, "", TIME).unwrap(), TIME).unwrap()
    }

    #[test]
    fn a_package_differs_in_its_signed_programs_and_their_digests_only() {
        type Pack = fn(&Tree) -> Vec<u8>;
        let zip: Pack = |t| archive::zip(t, TIME).unwrap();
        for (name, pack, (b, s)) in [("a.zip", zip, windows(0x203)), ("a.tar.gz", tar_gz as Pack, mac(64))] {
            let before = pack(&tree(&b, &b));
            assert_eq!(compare(name, &before, &before), Ok(()));
            assert_eq!(compare(name, &before, &pack(&tree(&s, &s))), Ok(()));
            let mut other = s.clone();
            other[0x1f0] ^= 1;
            let with = |path: &str, node: Option<Node>| {
                let mut t = tree(&s, &s);
                match node {
                    Some(n) => t.insert(path.into(), n),
                    None => t.remove(path),
                };
                pack(&t)
            };
            for (what, after) in [
                ("another program", pack(&tree(&other, &other))),
                ("the list of the approved one", pack(&tree(&s, &b))),
                ("the list of another", pack(&tree(&s, &other))),
                ("a text", with("p/docs/a.txt", Some(Node::file(0o644, b"tex!".to_vec())))),
                ("rights", with("p/docs/a.txt", Some(Node::file(0o755, b"text".to_vec())))),
                ("more", with("p/docs/b.txt", Some(Node::file(0o644, vec![])))),
                ("less", with("p/docs/a.txt", None)),
            ] {
                assert_eq!(compare(name, &before, &after), Err(Differ::Content), "{name}: {what}");
            }
            // Another time.
            let later: Pack = if name == "a.zip" {
                |t| archive::zip(t, TIME + 2).unwrap()
            } else {
                |t| archive::gzip(&archive::tar(t, "", TIME + 2).unwrap(), TIME + 2).unwrap()
            };
            assert_eq!(compare(name, &before, &later(&tree(&s, &s))), Err(Differ::Content), "{name}");
            // Bytes that a reader of the archive would not show.
            let hidden = [&pack(&tree(&s, &s))[..], b"hidden"].concat();
            assert!(matches!(compare(name, &before, &hidden), Err(Differ::Unknown(_))), "{name}");
        }
    }

    #[test]
    fn a_link_in_an_archive_keeps_its_target() {
        let with = |to: &str| {
            let mut t = tree(b"x", b"x");
            t.insert("p/l".into(), Node::Link(to.into()));
            t.insert("p/d".into(), Node::Dir);
            tar_gz(&t)
        };
        assert!(untar(&with("a")).is_ok());
        assert_eq!(compare("a.tar.gz", &with("a"), &with("b")), Err(Differ::Content));
    }

    fn installer_file(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/../../fixtures/rel/same/{name}.msi", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn an_installer_differs_in_its_signed_programs_and_what_follows_only() {
        let before = installer_file("before");
        for name in ["after", "signed"] {
            assert_eq!(compare("a.msi", &before, &installer_file(name)), Ok(()), "{name}");
        }
        assert_eq!(compare("a.msi", &before, &installer_file("other")), Err(Differ::Content));
    }

    /// Changed or cut anywhere, an installer is refused or has the approved content, and nothing breaks.
    #[test]
    fn a_changed_installer_does_no_harm() {
        let (before, after) = (installer_file("before"), installer_file("after"));
        let content = |b: &[u8]| {
            let s = msi::read(b)?.streams;
            msi::cabinet(s.get(&msi::stream_name("files.cab", false))?)
        };
        let approved = content(&after).unwrap();
        let mut accepted = 0;
        for i in 0..after.len() {
            let mut b = after.clone();
            b[i] ^= [1, 0x80][i % 2];
            if compare("a.msi", &before, &b).is_ok() {
                let now = content(&b).unwrap();
                assert!(now[0] == approved[0] && now.len() == approved.len(), "{i}");
                // What is free lies in the cabinet, the summary, or the times of the file itself.
                let (old, new) = (msi::read(&after).unwrap().streams, msi::read(&b).unwrap().streams);
                let summary: Vec<u16> = "\u{5}SummaryInformation".encode_utf16().collect();
                let free = [msi::stream_name("files.cab", false), summary];
                assert!(old.iter().all(|(name, s)| new.get(name) == Some(s) || free.contains(name)), "{i}");
                accepted += 1;
                // The program may have another signature, which the system judges.
                assert_eq!(but_for_signature(&approved[1].1, &now[1].1), Ok(()), "{i}");
            }
        }
        println!("{accepted} of {} bytes are free", after.len());
        for n in (0..after.len()).step_by(61) {
            let _ = compare("a.msi", &before, &after[..n]);
        }
        // Behind the last sector, and in the empty end of one.
        assert!(compare("a.msi", &before, &[&after[..], &[1]].concat()).is_err());
        assert_eq!(compare("a.msi", &before, &[&after[..], &[0]].concat()), Ok(()));
    }

    /// The library of Windows leaves remains of its own in the ends of small sectors.
    #[test]
    fn remains_in_an_installer_are_those_of_the_approved_one() {
        let (before, after) = (installer_file("before"), installer_file("after"));
        // A place that is in the store of the small streams and in none of them, by its number in the store.
        let place = |b: &[u8], nth: usize| {
            let free = |i: &usize| {
                let mut c = b.to_vec();
                c[*i] = 7;
                let clean = Compound { small: Vec::new(), ..msi::read(b).unwrap() };
                b[*i] == 0
                    && msi::read(&c).is_some_and(|c| {
                        c.streams == clean.streams && c.hides_nothing_new(&clean).is_err_and(|e| e.contains("small"))
                    })
            };
            (512..b.len()).filter(free).nth(nth).unwrap()
        };
        let with = |b: &[u8], nth: usize, value: u8| {
            let mut c = b.to_vec();
            c[place(b, nth)] = value;
            c
        };
        assert_eq!(compare("a.msi", &with(&before, 3, 7), &with(&after, 3, 7)), Ok(()));
        // Windows may have written over them.
        assert_eq!(compare("a.msi", &with(&before, 3, 7), &after), Ok(()));
        for (b, a) in [
            (before.clone(), with(&after, 3, 7)),
            (with(&before, 3, 8), with(&after, 3, 7)),
            (with(&before, 4, 7), with(&after, 3, 7)),
        ] {
            assert!(matches!(compare("a.msi", &b, &a), Err(Differ::Unknown(_))));
        }
    }

    #[test]
    fn a_disk_image_is_never_taken_for_the_same() {
        assert_eq!(compare("a.dmg", b"a", b"a"), Ok(()));
        assert!(matches!(compare("a.dmg", b"a", b"b"), Err(Differ::Unknown(_))));
    }
}
