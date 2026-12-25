//! One input of the fuzzers (`tests/fuzz.rs` and `fuzz/fuzz_targets/verify.rs`).

use fid_pkg::reader::{PackageOpener, PackageReader, PackageSource, ReadError};
use fid_pkg::{build_package, MemberInput, PackageInput, PkgPath};
use fid_verify::cli::{run, PROGRAM};
use std::io::Cursor;

/// A signed package that passes with [`TRUST`].
pub const SIGNED: &[u8] = include_bytes!("../../../../fixtures/pkg/golden/two-signatures.zip");
const TRUST: &[u8] = include_bytes!("../../../../fixtures/troot/roots/both.json");

/// The package is named `p`, the trust root `t`.
struct Memory(Vec<u8>);

impl PackageOpener for Memory {
    fn open_package(&self, handle: &str) -> Result<Box<dyn PackageSource>, ReadError> {
        Ok(Box::new(Cursor::new(if handle == "p" { self.0.clone() } else { TRUST.to_vec() })))
    }
}

/// The files of [`SIGNED`] as a package to build again, so without signatures.
pub fn signed_members() -> PackageInput {
    let mut r = PackageReader::open(Cursor::new(SIGNED)).unwrap();
    let m = r.manifest().clone();
    let member = |m: &fid_pkg::Member| MemberInput {
        path: PkgPath::parse(m.path.as_str()).unwrap(),
        media_type: m.media_type.clone(),
        body: r.read_member(m.path.as_str(), u64::MAX).unwrap().unwrap(),
    };
    PackageInput {
        created_by: m.created_by.clone(),
        evidence_tier: m.evidence_tier,
        profile_digest: m.profile_digest,
        kernel_manifest_digest: m.kernel_manifest_digest,
        result_count: 1,
        members: m.members.iter().map(member).collect(),
    }
}

/// Runs the whole program on the package `data` means: the bytes themselves if they begin like
/// a ZIP file; otherwise [`SIGNED`], unsigned, with the body of the file the first byte selects
/// replaced by the rest. The second kind has digests that fit, so it gets past the reader.
pub fn check(data: &[u8], base: &PackageInput) {
    let package = match data.split_first() {
        Some((&which, body)) if !data.starts_with(b"PK") => {
            let mut input = base.clone();
            let n = input.members.len();
            input.members[usize::from(which) % n].body = body.to_vec();
            build_package(&input).unwrap().container
        }
        _ => data.to_vec(),
    };
    let opener = Memory(package);
    for flag in ["--replay", "--fail-fast", "--json"] {
        let out = run(&opener, PROGRAM, &["p", "--trust-root", "t", flag]);
        assert!(matches!(out.code, 0..=15 | 64 | 70), "{}", out.code);
        assert_ne!(out.stdout.is_empty(), out.stderr.is_empty());
        if flag != "--json" {
            assert!(out.stdout.iter().chain(&out.stderr).all(|b| matches!(b, b' '..=b'~' | b'\n')));
        }
        if out.code == 0 {
            // Nothing but what was signed passes.
            let statement = |b: &[u8]| PackageReader::open(Cursor::new(b)).unwrap().statement_sha256();
            assert_eq!(statement(&opener.0), statement(SIGNED));
            assert_ne!(flag, "--replay");
        }
    }
}
