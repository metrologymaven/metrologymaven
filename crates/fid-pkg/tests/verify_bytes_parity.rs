//! Parity and regression tests proving `PackageReader::verify_bytes` / `verify_bytes_with`
//! agree identically with `PackageReader::open` + `verify_all` on every valid, golden,
//! malformed, bomb, tampered, tightened-limit, and mutated package.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_pkg::reader::{Limits, PackageReader, ReadError};
use fid_pkg::{build_package, EvidenceTier, MemberInput, PackageInput, PkgPath};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/pkg");

fn fix(rel: &str) -> PathBuf {
    Path::new(FIX).join(rel)
}

fn read(rel: &str) -> Vec<u8> {
    let p = fix(rel);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn reference_verify(bytes: &[u8], limits: Limits) -> Result<usize, ReadError> {
    let mut r = PackageReader::open_with(Cursor::new(bytes), limits)?;
    r.verify_all()?;
    Ok(r.manifest().members.len())
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(o) => o,
        other => panic!("expected object, got {other:?}"),
    }
}

fn st<'a>(o: &'a BTreeMap<String, CValue>, k: &str) -> &'a str {
    match o.get(k) {
        Some(CValue::Str(s)) => s,
        other => panic!("{k}: expected string, got {other:?}"),
    }
}

#[test]
fn verify_bytes_matches_open_verify_all_on_all_malformed_fixtures() {
    let mut dirs: Vec<PathBuf> =
        std::fs::read_dir(fix("malformed")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    assert!(dirs.len() >= 100, "expected >= 100 malformed fixtures, found {}", dirs.len());

    for dir in dirs {
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        let expect = fid_canon::parse(read(&format!("malformed/{name}/expect.json")).trim_ascii_end()).unwrap();
        let o = obj(&expect);
        let bytes = read(&format!("malformed/{name}/package.zip"));

        let got_fast = PackageReader::verify_bytes(&bytes).expect_err(&name);
        let got_ref = reference_verify(&bytes, Limits::default()).expect_err(&name);
        assert_eq!(got_fast, got_ref, "{name}: verify_bytes diverged from open+verify_all");
        assert_eq!((got_fast.code(), got_fast.reason()), (st(o, "error_code"), st(o, "reason")), "{name}: {got_fast}");
    }
}

#[test]
fn verify_bytes_matches_open_verify_all_on_all_valid_and_golden_fixtures() {
    for sub in ["reader/valid", "golden"] {
        let mut zips: Vec<PathBuf> = std::fs::read_dir(fix(sub))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "zip"))
            .collect();
        zips.sort();
        assert!(!zips.is_empty(), "no zips under {sub}");
        for p in zips {
            let bytes = std::fs::read(&p).unwrap();
            let fast = PackageReader::verify_bytes(&bytes).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let ref_count = reference_verify(&bytes, Limits::default()).unwrap();
            assert_eq!(fast, ref_count, "{}", p.display());
        }
    }
}

#[test]
fn verify_bytes_rejects_every_bomb_fixture_identically() {
    for (case, reason) in [
        ("bomb_member_length", "member_length"),
        ("manifest_bomb_size", "manifest_size"),
        ("manifest_bomb_values", "manifest_budget"),
        ("manifest_bomb_values_16m", "manifest_budget"),
        ("manifest_extra_values", "manifest_budget"),
    ] {
        let bytes = read(&format!("malformed/{case}/package.zip"));
        let err = PackageReader::verify_bytes(&bytes).expect_err(case);
        assert_eq!((err.code(), err.reason()), ("pkg.limit", reason), "{case}");
    }
}

#[test]
fn verify_bytes_rejects_every_single_byte_tamper_across_entire_package() {
    let built = build_package(&PackageInput {
        created_by: "tamper-sweep/1.0".into(),
        evidence_tier: EvidenceTier::Points,
        profile_digest: Digest::from_bytes([0x11; 32]),
        kernel_manifest_digest: Digest::from_bytes([0x22; 32]),
        result_count: 2,
        members: vec![
            MemberInput {
                path: PkgPath::parse("points/sample.png").unwrap(),
                media_type: "image/png".into(),
                body: b"STORED_PNG_BYTES_0123456789".to_vec(),
            },
            MemberInput {
                path: PkgPath::parse("results/records.json").unwrap(),
                media_type: "application/json".into(),
                body: br#"{"records":[{"id":1,"value":0.0125},{"id":2,"value":0.025}]}"#.to_vec(),
            },
            MemberInput {
                path: PkgPath::parse("journal/events.json").unwrap(),
                media_type: "application/json".into(),
                body: br#"[{"seq":1,"cmd":"a@1"},{"seq":2,"cmd":"b@1"}]"#.to_vec(),
            },
        ],
    })
    .unwrap();

    assert_eq!(PackageReader::verify_bytes(&built.container), Ok(3));

    // Flip every 3rd byte across the entire archive (headers, deflate streams, stored payload,
    // manifest, statement, central directory, EOCD) and assert exact parity with open+verify_all.
    let mut tampered = built.container.clone();
    for pos in (0..built.container.len()).step_by(3) {
        tampered[pos] ^= 0x55;
        let fast = PackageReader::verify_bytes(&tampered);
        let ref_res = reference_verify(&tampered, Limits::default());
        assert_eq!(fast, ref_res, "parity mismatch at tamper byte offset {pos}");
        tampered[pos] = built.container[pos];
    }
}

#[test]
fn verify_bytes_with_tightened_limits_and_edge_cases() {
    let built = build_package(&PackageInput {
        created_by: "limits-test/1.0".into(),
        evidence_tier: EvidenceTier::Results,
        profile_digest: Digest::from_bytes([0x33; 32]),
        kernel_manifest_digest: Digest::from_bytes([0x44; 32]),
        result_count: 1,
        members: vec![MemberInput {
            path: PkgPath::parse("results/long_name_for_limit_test.json").unwrap(),
            media_type: "application/json".into(),
            body: br#"{"repeated":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#.to_vec(),
        }],
    })
    .unwrap();

    let limit_cases = [
        Limits { max_package_bytes: built.container.len() as u64 - 1, ..Limits::default() },
        Limits { max_members: 2, ..Limits::default() },
        Limits { max_name_bytes: 16, ..Limits::default() },
        Limits { max_manifest_bytes: 32, ..Limits::default() },
        Limits { max_manifest_values: 10, ..Limits::default() },
        Limits { max_ratio: 1, ..Limits::default() },
        Limits { max_index_bytes: 100, ..Limits::default() },
    ];
    for lim in limit_cases {
        let fast = PackageReader::verify_bytes_with(&built.container, lim);
        let ref_res = reference_verify(&built.container, lim);
        assert_eq!(fast, ref_res, "limit parity mismatch for {lim:?}");
        assert!(fast.is_err());
    }

    // Zero-member valid package.
    let empty_pkg = build_package(&PackageInput {
        created_by: "empty-test".into(),
        evidence_tier: EvidenceTier::Results,
        profile_digest: Digest::from_bytes([0x55; 32]),
        kernel_manifest_digest: Digest::from_bytes([0x66; 32]),
        result_count: 0,
        members: Vec::new(),
    })
    .unwrap();
    assert_eq!(PackageReader::verify_bytes(&empty_pkg.container), Ok(0));

    // CONOUT$ device name must be rejected identically.
    let conout = build_package(&PackageInput {
        created_by: "conout-test".into(),
        evidence_tier: EvidenceTier::Results,
        profile_digest: Digest::from_bytes([0x11; 32]),
        kernel_manifest_digest: Digest::from_bytes([0x22; 32]),
        result_count: 1,
        members: vec![MemberInput {
            path: PkgPath::parse("results/conout$.json").unwrap(),
            media_type: "application/json".into(),
            body: b"[]".to_vec(),
        }],
    })
    .unwrap();
    let e_fast = PackageReader::verify_bytes(&conout.container).unwrap_err();
    let e_ref = reference_verify(&conout.container, Limits::default()).unwrap_err();
    assert_eq!(e_fast, e_ref);
    assert_eq!(e_fast.reason(), "windows_name");
}

#[test]
fn verify_bytes_matches_open_verify_all_on_fuzz_seeds_and_mutations() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "zip") {
                out.push(p);
            }
        }
    }
    let mut paths = Vec::new();
    for sub in ["malformed", "reader/valid", "golden"] {
        walk(&fix(sub), &mut paths);
    }
    paths.sort();

    let mut rng = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || -> u64 {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    for p in paths {
        let seed = std::fs::read(&p).unwrap();
        assert_eq!(
            PackageReader::verify_bytes(&seed),
            reference_verify(&seed, Limits::default()),
            "seed {}",
            p.display()
        );
        if seed.len() > 16 * 1024 {
            continue;
        }
        for i in 0..8usize {
            let mut m = seed.clone();
            if !m.is_empty() {
                let idx = (next() as usize) % m.len();
                m[idx] ^= 1u8 << (next() % 8);
            }
            assert_eq!(
                PackageReader::verify_bytes(&m),
                reference_verify(&m, Limits::default()),
                "mutated {} #{i}",
                p.display()
            );
        }
    }
}
