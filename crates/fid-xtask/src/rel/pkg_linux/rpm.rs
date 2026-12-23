//! A binary RPM (package format 3, header signatures with SHA-256 digests), written without
//! `rpmbuild` so that the same inputs give the same bytes on every build machine. Unsigned:
//! `ECO.REL.SIGN.OSSIGN` signs after the approval.

use crate::rel::pkg::archive::{gzip, Node, Tree};
use sha2::{Digest as _, Sha256};
use std::fmt::Write as _;

/// What the header says about the package.
#[derive(Debug, Clone)]
pub struct Meta<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub arch: &'a str,
    pub summary: &'a str,
    pub description: &'a str,
    pub licence: &'a str,
    pub homepage: &'a str,
    pub vendor: &'a str,
    /// `name` or `name >= version`.
    pub requires: &'a [String],
    pub recommends: &'a [String],
    pub time: u32,
}

const RELEASE: &str = "1";
const MAGIC: [u8; 8] = [0x8e, 0xad, 0xe8, 0x01, 0, 0, 0, 0];

enum Value {
    I16(Vec<u16>),
    I32(Vec<u32>),
    Str(String),
    Strs(Vec<String>),
    /// Text in the one locale `C`.
    I18n(String),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A header section. `region` is the tag that marks the whole section as immutable; `tags` must
/// be sorted by number.
fn header(region: u32, tags: &[(u32, Value)]) -> Result<Vec<u8>, String> {
    let int = |n: usize| u32::try_from(n).map_err(|_| "rpm: header too large".to_string());
    let (mut index, mut store) = (Vec::new(), Vec::new());
    let mut entry = |tag: u32, kind: u32, offset: u32, count: u32| {
        for v in [tag, kind, offset, count] {
            index.extend_from_slice(&v.to_be_bytes());
        }
    };
    let mut body = Vec::new();
    for (tag, value) in tags {
        let (kind, align, count) = match value {
            Value::I16(v) => (3, 2, v.len()),
            Value::I32(v) => (4, 4, v.len()),
            Value::Str(_) => (6, 1, 1),
            Value::Strs(v) => (8, 1, v.len()),
            Value::I18n(_) => (9, 1, 1),
        };
        store.resize(store.len().next_multiple_of(align), 0);
        body.push((*tag, kind, int(store.len())?, int(count)?));
        let mut text = |s: &str| {
            store.extend_from_slice(s.as_bytes());
            store.push(0);
        };
        match value {
            Value::I16(v) => v.iter().for_each(|n| store.extend_from_slice(&n.to_be_bytes())),
            Value::I32(v) => v.iter().for_each(|n| store.extend_from_slice(&n.to_be_bytes())),
            Value::Str(s) | Value::I18n(s) => text(s),
            Value::Strs(v) => v.iter().for_each(|s| text(s)),
        }
    }
    let count = int(tags.len() + 1)?;
    entry(region, 7, int(store.len())?, 16);
    body.into_iter().for_each(|(t, k, o, c)| entry(t, k, o, c));
    // The region's trailer: an entry whose offset is minus the size of the index.
    for v in [region, 7, (count * 16).wrapping_neg(), 16] {
        store.extend_from_slice(&v.to_be_bytes());
    }
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(&int(store.len())?.to_be_bytes());
    out.extend_from_slice(&index);
    out.extend_from_slice(&store);
    Ok(out)
}

fn cpio(
    out: &mut Vec<u8>,
    name: &str,
    inode: usize,
    mode: u32,
    links: u32,
    time: u32,
    data: &[u8],
) -> Result<(), String> {
    let size = u32::try_from(data.len()).map_err(|_| format!("{name}: 4 GiB or more"))?;
    let fields = [inode as u32, mode, 0, 0, links, time, size, 0, 0, 0, 0, name.len() as u32 + 1, 0];
    let mut head = "070701".to_string();
    fields.iter().for_each(|f| {
        let _ = write!(head, "{f:08x}");
    });
    out.extend_from_slice(head.as_bytes());
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
    Ok(())
}

/// Builds the package of `files` (absolute paths without the leading `/`). Folders listed in
/// `files` belong to the package.
pub fn build(meta: &Meta<'_>, files: &Tree) -> Result<Vec<u8>, String> {
    let mut payload = Vec::new();
    let (mut dirs, mut dir_index, mut bases) = (Vec::<String>::new(), Vec::new(), Vec::new());
    let (mut sizes, mut modes, mut digests, mut links) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut total = 0u32;
    for (i, (path, node)) in files.iter().enumerate() {
        let (kind, data, digest, link) = match node {
            Node::Dir => (0o040_000, &[][..], String::new(), String::new()),
            Node::File { data, .. } => (0o100_000, data.as_slice(), hex(&Sha256::digest(data)), String::new()),
            Node::Link(to) => (0o120_000, to.as_bytes(), String::new(), to.clone()),
        };
        let mode = kind | node.mode();
        let nlink = if *node == Node::Dir { 2 } else { 1 };
        cpio(&mut payload, &format!("./{path}"), i + 1, mode, nlink, meta.time, data)?;
        let full = format!("/{path}");
        let at = full.rfind('/').map_or(0, |i| i + 1);
        let dir = full[..at].to_string();
        let index = dirs.iter().position(|d| *d == dir).unwrap_or_else(|| {
            dirs.push(dir);
            dirs.len() - 1
        });
        dir_index.push(index as u32);
        bases.push(full[at..].to_string());
        let size = if *node == Node::Dir { 4096 } else { data.len() as u32 };
        total = total.checked_add(size).ok_or("rpm: 4 GiB or more")?;
        sizes.push(size);
        modes.push(mode as u16);
        digests.push(digest);
        links.push(link);
    }
    cpio(&mut payload, "TRAILER!!!", 0, 0, 1, 0, &[])?;
    let packed = gzip(&payload, 0)?;

    // Requirements, sorted by name: flag 0x0c is `>=`, 0x0100_000a marks an rpm feature (`<=`).
    let mut requires: Vec<(&str, u32, &str)> = vec![
        ("rpmlib(CompressedFileNames)", 0x0100_000a, "3.0.4-1"),
        ("rpmlib(FileDigests)", 0x0100_000a, "4.6.0-1"),
        ("rpmlib(PayloadFilesHavePrefix)", 0x0100_000a, "4.0-1"),
    ];
    if meta.version.contains('~') {
        requires.push(("rpmlib(TildeInVersions)", 0x0100_000a, "4.10.0-1"));
    }
    for r in meta.requires {
        match r.split_once(" >= ") {
            Some((n, v)) => requires.push((n, 0x0c, v)),
            None if !r.contains(' ') => requires.push((r, 0, "")),
            None => return Err(format!("rpm: cannot read requirement {r:?}")),
        }
    }
    requires.sort_unstable();
    let n = files.len();
    let text = |s: &str| Value::Str(s.to_string());
    let same = |s: &str| Value::Strs(vec![s.to_string(); n]);
    let evr = format!("{}-{RELEASE}", meta.version);
    let mut tags = vec![
        (100, Value::Strs(vec!["C".into()])),
        (1000, text(meta.name)),
        (1001, text(meta.version)),
        (1002, text(RELEASE)),
        (1004, Value::I18n(meta.summary.into())),
        (1005, Value::I18n(meta.description.into())),
        (1006, Value::I32(vec![meta.time])),
        (1007, text("localhost")),
        (1009, Value::I32(vec![total])),
        (1011, text(meta.vendor)),
        (1014, text(meta.licence)),
        (1016, Value::I18n("Unspecified".into())),
        (1020, text(meta.homepage)),
        (1021, text("linux")),
        (1022, text(meta.arch)),
        (1028, Value::I32(sizes)),
        (1030, Value::I16(modes)),
        (1033, Value::I16(vec![0; n])),
        (1034, Value::I32(vec![meta.time; n])),
        (1035, Value::Strs(digests)),
        (1036, Value::Strs(links)),
        (1037, Value::I32(vec![0; n])),
        (1039, same("root")),
        (1040, same("root")),
        (1044, text(&format!("{}-{evr}.src.rpm", meta.name))),
        (1045, Value::I32(vec![u32::MAX; n])),
        (1047, Value::Strs(vec![meta.name.into()])),
        (1048, Value::I32(requires.iter().map(|r| r.1).collect())),
        (1049, Value::Strs(requires.iter().map(|r| r.0.to_string()).collect())),
        (1050, Value::Strs(requires.iter().map(|r| r.2.to_string()).collect())),
        (1095, Value::I32(vec![1; n])),
        (1096, Value::I32((1..=n as u32).collect())),
        (1097, same("")),
        (1112, Value::I32(vec![8])),
        (1113, Value::Strs(vec![evr])),
        (1116, Value::I32(dir_index)),
        (1117, Value::Strs(bases)),
        (1118, Value::Strs(dirs)),
        (1124, text("cpio")),
        (1125, text("gzip")),
        (1126, text("9")),
        (5011, Value::I32(vec![8])),
        (5092, Value::Strs(vec![hex(&Sha256::digest(&packed))])),
        (5093, Value::I32(vec![8])),
    ];
    if !meta.recommends.is_empty() {
        // Name, version and flags, in the order of their numbers before 5092.
        let n = meta.recommends.len();
        let rows = [
            (5046, Value::Strs(meta.recommends.to_vec())),
            (5047, Value::Strs(vec![String::new(); n])),
            (5048, Value::I32(vec![0; n])),
        ];
        let at = tags.partition_point(|(tag, _)| *tag < 5046);
        tags.splice(at..at, rows);
    }
    let main = header(63, &tags)?;
    let size = u32::try_from(main.len() + packed.len()).map_err(|_| "rpm: 4 GiB or more")?;
    let unpacked = u32::try_from(payload.len()).map_err(|_| "rpm: 4 GiB or more")?;
    let signature =
        [(273, text(&hex(&Sha256::digest(&main)))), (1000, Value::I32(vec![size])), (1007, Value::I32(vec![unpacked]))];

    // The lead: magic, format 3.0, binary, architecture number, name, Linux, header signatures.
    let mut out = vec![0xed, 0xab, 0xee, 0xdb, 3, 0, 0, 0, 0, 1];
    let name = format!("{}-{}-{RELEASE}", meta.name, meta.version);
    out.extend(name.bytes().take(65));
    out.resize(76, 0);
    out.extend_from_slice(&[0, 1, 0, 5]);
    out.resize(96, 0);
    out.extend_from_slice(&header(62, &signature)?);
    out.resize(out.len().next_multiple_of(8), 0);
    out.extend_from_slice(&main);
    out.extend_from_slice(&packed);
    Ok(out)
}
