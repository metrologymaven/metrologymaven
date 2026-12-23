//! Acceptance criteria of spec node `RPT.OUTPUT.META`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_reg::write::{STALE_AFTER, TMP_PREFIX};
use fid_io_reg::{AtomicWriter, Principal, RootAccess, RootId, RootSet, WriteOptions};
use fid_report::bind::ResolvedReport;
use fid_report_out::{ExportError, ExportMeta, ExportName, ExportReceipt, ExportSink, RendererVersion};
use fid_types::Digest;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

const RESOLVED: &[u8] = include_bytes!("../../../fixtures/rpt/output/resolved_small.json");
const META: &[u8] = include_bytes!("../../../fixtures/rpt/output/resolved_small.meta.json");

/// A folder with three export roots: `exports`, the local one; `remote`, which is not named as local;
/// and `inbox`, which is for imports.
struct Roots {
    base: PathBuf,
    set: RootSet,
    local: BTreeSet<RootId>,
}

impl Roots {
    fn new(test: &str) -> Roots {
        let base = std::env::temp_dir().join(format!("fid-report-out-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let mut set = RootSet::new();
        let id = |s| RootId::new(s).unwrap();
        for (name, access) in
            [("exports", RootAccess::Export), ("remote", RootAccess::Export), ("inbox", RootAccess::Import)]
        {
            fs::create_dir_all(base.join(name)).unwrap();
            set.insert(id(name), access, base.join(name));
        }
        Roots { base, set, local: [id("exports"), id("inbox"), id("gone")].into() }
    }

    fn write(&self, root: &str, name: &str, bytes: &[u8], overwrite: bool) -> Result<ExportReceipt, ExportError> {
        ExportSink::new(&self.set, &self.local).write(Principal::Agent, root, name, bytes, overwrite)
    }

    /// The names in all three roots.
    fn files(&self) -> Vec<String> {
        let mut names = Vec::new();
        for root in ["exports", "remote", "inbox"] {
            for e in fs::read_dir(self.base.join(root)).unwrap() {
                names.push(format!("{root}/{}", e.unwrap().file_name().to_str().unwrap()));
            }
        }
        names.sort();
        names
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.base.join("exports").join(name)).unwrap()
    }
}

impl Drop for Roots {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn sha256(bytes: &[u8]) -> Digest {
    Digest::from_bytes(Sha256::digest(bytes).into())
}

/// SplitMix64.
fn seeded(seed: u64, len: usize) -> Vec<u8> {
    let mut s = seed;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = s;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        out.extend((z ^ (z >> 31)).to_le_bytes());
    }
    out.truncate(len);
    out
}

#[test]
fn ac1_the_record_has_the_golden_bytes() {
    let mut resolved = ResolvedReport::from_canonical_bytes(RESOLVED).unwrap();
    let record = |r: &ResolvedReport| {
        let renderer = RendererVersion::new("pdf", "1.0.0").unwrap();
        ExportMeta::new(r, renderer).to_canonical_bytes().unwrap()
    };
    assert_eq!(String::from_utf8(record(&resolved)), String::from_utf8(META.to_vec()));
    // Formatters in another order, or one of them twice, are the same formatters.
    let formatters = &mut resolved.provenance.formatters;
    formatters.reverse();
    formatters.push(formatters[0].clone());
    assert_eq!(record(&resolved), META);
    // Without a template the member is null.
    resolved.provenance.template = None;
    assert!(String::from_utf8(record(&resolved)).unwrap().ends_with(r#""template":null}"#));
}

#[test]
fn a_renderer_has_a_printable_id_and_version() {
    let long = "x".repeat(65);
    for (id, version) in [
        ("", "1"),
        ("pdf", ""),
        ("p df", "1"),
        ("pdf", "1\n"),
        (&long, "1"),
        ("pdf", "\u{e9}"),
        ("me@host", "1"),
        ("pdf", "2026-12-13T10:00:00Z"),
    ] {
        let e = RendererVersion::new(id, version).unwrap_err();
        assert_eq!(e.code(), "report.export_renderer_invalid", "{id:?} {version:?}");
    }
    assert!(RendererVersion::new(&long[..64], "1").is_ok());
}

#[test]
fn ac2_a_file_is_written_whole() {
    let r = Roots::new("ac2");
    let bytes = seeded(7, 1 << 20);
    let receipt = r.write("root://exports", "report_a.pdf", &bytes, false).unwrap();
    assert_eq!((receipt.root.to_string().as_str(), receipt.name.as_str()), ("root://exports", "report_a.pdf"));
    assert_eq!((receipt.bytes, receipt.sha256), (1 << 20, sha256(&bytes)));
    assert_eq!(r.read("report_a.pdf"), bytes);
    assert_eq!(r.files(), ["exports/report_a.pdf"]);
    assert_eq!(r.write("root://exports/", "empty.csv", b"", false).unwrap().bytes, 0);
}

/// AC-3: nobody writes to a path.
#[test]
fn ac3_a_path_is_not_a_root() {
    let r = Roots::new("ac3");
    let sink = ExportSink::new(&r.set, &r.local);
    let path = r.base.join("exports");
    let path = path.to_str().unwrap();
    for principal in [Principal::Agent, Principal::Script, Principal::Human] {
        for root in [path, "exports", "", ".", "root://exports/sub", "root://exports/..", "root://exports//"] {
            let e = sink.write(principal, root, "a.pdf", b"x", false).unwrap_err();
            assert_eq!(e, ExportError::RawPathForbidden, "{principal:?} {root}");
        }
    }
    assert_eq!(r.files(), [""; 0]);
}

#[test]
fn ac4_a_refused_name_is_told_why() {
    let r = Roots::new("ac4");
    let (long, umlauts) = ("a".repeat(129), "\u{e4}".repeat(65));
    let bad = [
        ("../x.pdf", "cannot have the character / in it"),
        (".hidden", "cannot start with a dot"),
        ("a/b.pdf", "the character /"),
        (&long, "It has 129 bytes, and 128 are allowed"),
        (&umlauts, "It has 130 bytes"),
        ("", "has no name"),
        ("a\\b", "the character \\"),
        ("a:b", "the character :"),
        ("a*.pdf", "the character *"),
        ("a?.pdf", "the character ?"),
        ("\"a\".pdf", "the character \""),
        ("<a.pdf", "the character <"),
        ("a>.pdf", "the character >"),
        ("a|b.pdf", "the character |"),
        ("a\0", "the invisible character U+0000"),
        ("a\nb.pdf", "the invisible character U+000A"),
        ("a\u{202e}fdp.exe", "the invisible character U+202E"),
        ("..", "cannot start with a dot"),
        ("a.", "cannot end with a dot"),
        (" a.pdf", "cannot start with a blank"),
        ("a.pdf ", "cannot end with a blank"),
        ("a.pdf\u{3000}", "cannot end with the invisible character U+3000"),
        ("con.pdf", "the name con: Windows"),
        ("NUL", "the name NUL"),
        ("lpt1.x.pdf", "the name lpt1"),
    ];
    for (name, why) in bad {
        let e = r.write("root://exports", name, b"x", true).unwrap_err();
        assert_eq!(e.code(), "report.export_name_invalid", "{name:?}");
        assert!(e.to_string().contains(why), "{name:?}: {e}");
    }
    assert_eq!(r.files(), [""; 0]);
    let joined = "\u{645}\u{6cc}\u{200c}\u{62e}.pdf";
    for name in [
        &long[..128],
        "A-b_c.1.pdf",
        "-x",
        "com.pdf",
        "Pr\u{fc}f block.pdf",
        "\u{691c}\u{67fb}\u{6210}\u{7e3e}\u{66f8} 1.pdf",
        "a (2), b & c's #1 100%.pdf",
        joined,
    ] {
        assert_eq!(ExportName::parse(name).unwrap().as_str(), name);
        let receipt = r.write("root://exports", name, name.as_bytes(), false).unwrap();
        assert_eq!((receipt.name.as_str(), r.read(name)), (name, name.as_bytes().to_vec()));
    }
}

/// A letter with a mark can be one character or two. It is the same name, so there is one file, also if another program
/// wrote the file that is there.
#[test]
fn a_name_that_is_composed_differently_is_the_same_file() {
    let (one, two) = ("Pr\u{fc}f.pdf", "Pru\u{308}f.pdf");
    assert_ne!(one, two);
    assert_eq!(ExportName::parse(two).unwrap(), ExportName::parse(one).unwrap());
    for (before, after) in [(one, two), (two, one)] {
        let r = Roots::new("nfc");
        fs::write(r.base.join("exports").join(before), b"first").unwrap();
        let e = r.write("root://exports", after, b"second", false).unwrap_err();
        assert_eq!(e.code(), "report.export_exists");
        let receipt = r.write("root://exports", after, b"second", true).unwrap();
        // One file, and it has the name that the receipt says, whatever was there before.
        assert_eq!((r.files().len(), receipt.name.as_str()), (1, one));
        assert_eq!(r.read(one), b"second");
    }
}

#[test]
fn ac5_an_existing_file_is_replaced_only_on_request() {
    let r = Roots::new("ac5");
    r.write("root://exports", "report_a.pdf", b"first", false).unwrap();
    let e = r.write("root://exports", "report_a.pdf", b"second one", false).unwrap_err();
    assert_eq!(e.to_string(), "report.export_exists{report_a.pdf}");
    assert_eq!(r.read("report_a.pdf"), b"first");
    let receipt = r.write("root://exports", "report_a.pdf", b"second one", true).unwrap();
    assert_eq!((receipt.bytes, receipt.sha256), (10, sha256(b"second one")));
    assert_eq!(r.read("report_a.pdf"), b"second one");
    // A folder of that name is not replaced.
    fs::create_dir(r.base.join("exports/folder")).unwrap();
    let e = r.write("root://exports", "folder", b"x", true).unwrap_err();
    assert_eq!(e.to_string(), "report.export_io{not_a_regular_file}");
    assert_eq!(r.files(), ["exports/folder", "exports/report_a.pdf"]);
}

#[test]
fn ac6_only_local_roots_are_written_to() {
    let r = Roots::new("ac6");
    let refusal = |root| r.write(root, "a.pdf", b"x", false).unwrap_err().to_string();
    assert_eq!(refusal("root://remote"), "report.export_root_not_local{remote}");
    assert_eq!(refusal("root://unknown"), "root_not_found");
    // Named as local, but not an export root.
    assert_eq!(refusal("root://inbox"), "root_not_found");
    assert_eq!(refusal("root://gone"), "root_not_found");
    assert_eq!(refusal("root://no spaces"), "root_not_found");
    assert_eq!(r.files(), [""; 0]);
}

/// AC-6: a root named as local that is on a network share, here this computer's own. Nothing is left on
/// the share. Where the share cannot be opened, there is nothing to test.
#[cfg(windows)]
#[test]
fn ac6_a_network_share_is_not_local() {
    let mut r = Roots::new("ac6-share");
    let folder = r.base.join("exports");
    let share = folder.to_str().unwrap().replacen(':', "$", 1);
    let share = PathBuf::from(format!(r"\\localhost\{share}"));
    if fs::read_dir(&share).is_err() {
        eprintln!("skipped: the share of this computer cannot be read");
        return;
    }
    r.set.insert(RootId::new("exports").unwrap(), RootAccess::Export, share);
    for overwrite in [false, true] {
        let e = r.write("root://exports", "a.pdf", b"x", overwrite).unwrap_err();
        assert_eq!(e.to_string(), "report.export_root_not_local{exports}");
    }
    assert_eq!(r.files(), [""; 0]);
}

/// A root whose folder is gone, or is a file.
#[test]
fn a_root_that_is_no_folder_is_named_so() {
    let r = Roots::new("no-folder");
    fs::remove_dir(r.base.join("exports")).unwrap();
    let e = r.write("root://exports", "a.pdf", b"x", false).unwrap_err();
    assert_eq!(e.to_string(), "report.export_io{not_found}");
    fs::write(r.base.join("exports"), b"").unwrap();
    let e = r.write("root://exports", "a.pdf", b"x", false).unwrap_err();
    assert_eq!(e.to_string(), "report.export_io{not_a_folder}");
    fs::remove_file(r.base.join("exports")).unwrap();
    fs::create_dir(r.base.join("exports")).unwrap();
}

/// AC-7: a process that dies before the move leaves the file as it was. What it leaves behind is
/// removed once nobody can still be writing it.
#[test]
fn ac7_a_crash_leaves_the_old_file() {
    let r = Roots::new("ac7");
    r.write("root://exports", "report_a.pdf", b"original", false).unwrap();
    let target = r.set.resolve_export(Principal::Agent, "root://exports/report_a.pdf").unwrap();
    let mut dying = AtomicWriter::create(target, WriteOptions::overwrite(true)).unwrap();
    dying.write_bytes(b"never finished").unwrap();
    dying.prepare().unwrap();
    let left = dying.tmp_name().to_str().unwrap().to_owned();
    std::mem::forget(dying);
    assert_eq!(r.read("report_a.pdf"), b"original");

    // It may belong to an export that is still running, so it stays at first.
    r.write("root://exports", "report_b.pdf", b"b", false).unwrap();
    assert_eq!(r.files(), [format!("exports/{left}"), "exports/report_a.pdf".into(), "exports/report_b.pdf".into()]);

    // One from 2020, by its name and by its date.
    let old = format!("{TMP_PREFIX}01700000-0000-7000-8000-000000000000");
    let path = r.base.join("exports").join(&old);
    fs::write(&path, b"old").unwrap();
    let then = SystemTime::now() - 2 * STALE_AFTER;
    fs::File::options().write(true).open(&path).unwrap().set_modified(then).unwrap();
    r.write("root://exports", "report_c.pdf", b"c", false).unwrap();
    assert!(!path.exists());
}
