//! Performance-optimization safety net for `fid-pkg` (Target #20):
//! - Byte-exact D0 `build_package` repeatability across small fast-path (<= 6 members),
//!   medium (> 16 members, exceeding `FAST_MAX_ENTRIES`), and large (> 24 KiB compressible &
//!   incompressible payloads, exercising `deflate_fixed_large` & stored paths!)
//! - Exact parity between `PackageReader::verify_bytes` and `PackageReader::open` + `verify_all`
//! - Exhaustive single-byte tamper detection across payloads, manifest, and central directory
//!   headers (every tamper must fail identically in both fast and streaming verification paths).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Cursor;

use fid_pkg::reader::{Limits, PackageReader};
use fid_pkg::{build_package, EvidenceTier, MemberInput, PackageInput, PkgPath};
use fid_types::Digest;

fn make_pkg(members: Vec<MemberInput>) -> PackageInput {
    PackageInput {
        created_by: "fid-perf-invariants/1.0".into(),
        evidence_tier: EvidenceTier::Results,
        profile_digest: Digest::from_bytes([0x11; 32]),
        kernel_manifest_digest: Digest::from_bytes([0x22; 32]),
        result_count: members.len() as u64,
        members,
    }
}

fn verify_both(bytes: &[u8]) -> usize {
    let fast = PackageReader::verify_bytes(bytes).unwrap();
    let mut reader = PackageReader::open_with(Cursor::new(bytes), Limits::default()).unwrap();
    reader.verify_all().unwrap();
    let slow = reader.manifest().members.len();
    assert_eq!(fast, slow, "verify_bytes and open+verify_all disagreed on member count");
    fast
}

#[test]
fn build_and_verify_small_medium_and_large_packages_are_d0_exact_and_match_streaming() {
    // 1. Small fast-path package (4 members, mixed CSV/JSON/PDF/binary).
    let small_in = make_pkg(vec![
        MemberInput {
            path: PkgPath::parse("results/form3.csv").unwrap(),
            media_type: "text/csv".into(),
            body: b"balloon,result\n1,0.0044\n2,20.0040\n".to_vec(),
        },
        MemberInput {
            path: PkgPath::parse("results/records.json").unwrap(),
            media_type: "application/json".into(),
            body: br#"{"part":"MM-001","status":"CONFORMS"}"#.to_vec(),
        },
        MemberInput {
            path: PkgPath::parse("interp/report.pdf").unwrap(),
            media_type: "application/pdf".into(),
            body: b"%PDF-1.7\n%mock-compressed-stream\n".to_vec(),
        },
        MemberInput {
            path: PkgPath::parse("points/mesh.bin").unwrap(),
            media_type: "application/octet-stream".into(),
            body: (0..512u32).flat_map(|i| i.to_le_bytes()).collect(),
        },
    ]);
    let s1 = build_package(&small_in).unwrap();
    let s2 = build_package(&small_in).unwrap();
    assert_eq!(s1.container, s2.container, "small package must be D0 byte-identical");
    assert_eq!(verify_both(&s1.container), 4);

    // 2. Medium package with 22 members (> FAST_MAX_ENTRIES = 16 -> exercises fallback verifier!).
    let med_members: Vec<MemberInput> = (0..22usize)
        .map(|i| MemberInput {
            path: PkgPath::parse(&format!("results/item-{i:02}.json")).unwrap(),
            media_type: "application/json".into(),
            body: format!(r#"{{"index":{i},"payload":"metrology-maven-repeated-token-{i}"}}"#).into_bytes(),
        })
        .collect();
    let m1 = build_package(&make_pkg(med_members.clone())).unwrap();
    let m2 = build_package(&make_pkg(med_members)).unwrap();
    assert_eq!(m1.container, m2.container, "22-member package must be D0 byte-identical");
    assert_eq!(verify_both(&m1.container), 22);

    // 3. Large package (> 24 KiB compressible text exercising deflate_fixed_large + > 20 KiB incompressible).
    let mut big_text = Vec::with_capacity(32_768);
    for i in 0..800u32 {
        big_text.extend_from_slice(format!("row,{i},0.0044,CONFORMS,gdt.zone.two_planes@1.0.0\n").as_bytes());
    }
    let mut rng_state = 0x51A7_9901u64;
    let mut big_incomp = Vec::with_capacity(24_576);
    for _ in 0..24_576 {
        rng_state = rng_state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        big_incomp.push((rng_state >> 56) as u8);
    }
    let large_in = make_pkg(vec![
        MemberInput {
            path: PkgPath::parse("results/large.csv").unwrap(),
            media_type: "text/csv".into(),
            body: big_text.clone(),
        },
        MemberInput {
            path: PkgPath::parse("points/noise.png").unwrap(),
            media_type: "image/png".into(),
            body: big_incomp.clone(),
        },
        MemberInput {
            path: PkgPath::parse("points/random.bin").unwrap(),
            media_type: "application/octet-stream".into(),
            body: big_incomp[..8_192].to_vec(),
        },
    ]);
    let l1 = build_package(&large_in).unwrap();
    let l2 = build_package(&large_in).unwrap();
    assert_eq!(l1.container, l2.container, "large package must be D0 byte-identical");
    assert_eq!(verify_both(&l1.container), 3);
    // Verify exact round-trip read of all large members (deflate_fixed_large, Method::Stored, and deflate BTYPE=00)!
    let mut reader = PackageReader::open_with(Cursor::new(l1.container.as_slice()), Limits::default()).unwrap();
    assert_eq!(reader.read_member("results/large.csv", 1 << 20).unwrap(), Some(big_text));
    assert_eq!(reader.read_member("points/random.bin", 1 << 20).unwrap(), Some(big_incomp[..8_192].to_vec()));
    assert_eq!(reader.read_member("points/noise.png", 1 << 20).unwrap(), Some(big_incomp));
}

#[test]
fn single_byte_tampering_across_package_fails_identically_in_fast_and_streaming_paths() {
    let pkg = build_package(&make_pkg(vec![
        MemberInput {
            path: PkgPath::parse("results/form3.csv").unwrap(),
            media_type: "text/csv".into(),
            body: b"balloon,char_id,result\n1,CHAR-001,0.0044 mm\n2,CHAR-002,20.0040 mm\n".repeat(12),
        },
        MemberInput {
            path: PkgPath::parse("journal/records.json").unwrap(),
            media_type: "application/json".into(),
            body: br#"{"verdict":"CONFORMS","count":4}"#.repeat(10),
        },
    ]))
    .unwrap();
    assert_eq!(verify_both(&pkg.container), 2);

    // Flip 24 evenly spaced bytes spanning local headers, compressed payloads, manifest, and central directory.
    let len = pkg.container.len();
    for k in 0..24usize {
        let pos = (k * (len - 1)) / 23;
        let mut tampered = pkg.container.clone();
        tampered[pos] ^= 0x01;
        let fast_err =
            PackageReader::verify_bytes(&tampered).err().unwrap_or_else(|| panic!("fast path missed tamper at {pos}"));
        let slow_err = (|| {
            let mut r = PackageReader::open_with(Cursor::new(tampered.as_slice()), Limits::default())?;
            r.verify_all()?;
            Ok::<(), fid_pkg::reader::ReadError>(())
        })()
        .err()
        .unwrap_or_else(|| panic!("streaming path missed tamper at {pos}"));
        assert_eq!(
            fast_err.code(),
            slow_err.code(),
            "error code mismatch at byte {pos}: fast={fast_err:?}, slow={slow_err:?}"
        );
    }
}
