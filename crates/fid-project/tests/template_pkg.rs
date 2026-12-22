//! Model-layer tests for `CORE.PRJ.TPL.PKG` (`REQ-001`..`REQ-005`, `AC-1`..`AC-4`).
//!
//! 100% `wasm32-wasip1`-compatible: reads committed fixtures strictly via `CARGO_MANIFEST_DIR`
//! and never writes to `temp_dir()` or OS-only paths.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue, Sha256Hasher};
use fid_project::template_pkg::{
    blob_filename, sort_summaries, truncate_summary_error, validate_rfc3339_utc, ElementDef, GroupDef, LoadLimits,
    MemoryPackageSource, PackageEntry, PackageEntryKind, PackageListing, PackageSource, Template, TemplateError,
    TemplateManifest, TemplateStatus, TemplateSummary, LIST_TEMPLATES, MANIFEST_FILE, MAX_BLOB_BYTES,
    MAX_MANIFEST_BYTES, MAX_PACKAGE_BYTES, MAX_SUMMARY_ERROR_CHARS, STREAM_BUF_BYTES, UNNAMED_ENTRY_LABEL,
};
use fid_project::{MetaTarget, Tag, Untrusted, Uuid, MAX_GROUP_DEPTH};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/core/prj/tpl/pkg")
}

fn load_fixture_dir_into_memory(subdir: &str) -> MemoryPackageSource {
    let dir = fixture_root().join(subdir);
    let mut mem = MemoryPackageSource::new(format!("root:imports/{subdir}"));
    for entry in fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_str().unwrap().to_string();
        let path = entry.path();
        if path.is_file() {
            mem.insert_file(name, fs::read(&path).unwrap());
        } else if path.is_dir() {
            mem.insert_non_file(name, PackageEntryKind::Folder);
        }
    }
    mem
}

fn expected_fixture_id() -> Digest {
    let raw = fs::read_to_string(fixture_root().join("expected_id.txt")).unwrap();
    Digest::parse(raw.trim()).unwrap()
}

fn good_manifest_bytes() -> Vec<u8> {
    fs::read(fixture_root().join("good").join(MANIFEST_FILE)).unwrap()
}

fn good_manifest_obj() -> BTreeMap<String, CValue> {
    let CValue::Obj(map) = parse(&good_manifest_bytes()).unwrap() else {
        panic!("good fixture manifest must be a JSON object");
    };
    map
}

fn mem_from_manifest_bytes(bytes: Vec<u8>) -> MemoryPackageSource {
    let mut mem = MemoryPackageSource::new("root:imports/synth");
    mem.insert_file(MANIFEST_FILE, bytes);
    mem
}

// ------------------------------------------------------------------ AC-1 & Decision 2

#[test]
fn ac1_good_fixture_loads_and_matches_expected_id() {
    let mem = load_fixture_dir_into_memory("good");
    let expected = expected_fixture_id();

    let tpl = Template::load(&mem).unwrap();
    assert_eq!(tpl.id, expected);
    assert_eq!(tpl.manifest.schema_version, 1);
    assert_eq!(tpl.manifest.blobs.len(), 3);
    assert_eq!(tpl.root_handle.as_untrusted_str(), "root:imports/good");
    assert_eq!(tpl.manifest.to_canonical_bytes().unwrap(), good_manifest_bytes());
    assert_eq!(tpl.manifest.id().unwrap(), expected);
    assert_eq!(mem.manifest_opens(), 1);
    assert_eq!(mem.list_calls(), 1);
    assert_eq!(mem.blob_opens(), 3);

    // load_expected succeeds with matching ID and fails with integrity on mismatch.
    let tpl2 = Template::load_expected(&mem, expected).unwrap();
    assert_eq!(tpl2.id, expected);

    let wrong = Digest::TOMBSTONE;
    let err = Template::load_expected(&mem, wrong).unwrap_err();
    assert_eq!(err.code(), "integrity");
    assert_eq!(err.failing_item(), Some(MANIFEST_FILE));
}

#[test]
fn content_digest_excludes_created_while_literal_id_hashes_full_manifest() {
    let mem = load_fixture_dir_into_memory("good");
    let tpl = Template::load(&mem).unwrap();

    let mut m2 = tpl.manifest.clone();
    m2.created = "2027-01-15T09:30:00Z".to_string();

    assert_ne!(tpl.manifest.id().unwrap(), m2.id().unwrap());
    assert_eq!(tpl.manifest.content_digest().unwrap(), m2.content_digest().unwrap());
}

// ------------------------------------------------------------------ AC-2

#[test]
fn ac2_bad_blob_missing_blob_and_extra_file_fail_with_integrity_naming_item() {
    let good = Template::load(&load_fixture_dir_into_memory("good")).unwrap();
    let blob0 = blob_filename(&good.manifest.blobs[0]).to_string();
    let blob1 = blob_filename(&good.manifest.blobs[1]).to_string();

    let err_bad = Template::load(&load_fixture_dir_into_memory("bad_blob")).unwrap_err();
    assert_eq!(err_bad.code(), "integrity");
    assert_eq!(err_bad.failing_item(), Some(blob0.as_str()));

    let err_missing = Template::load(&load_fixture_dir_into_memory("missing_blob")).unwrap_err();
    assert_eq!(err_missing.code(), "integrity");
    assert_eq!(err_missing.failing_item(), Some(blob1.as_str()));

    let err_extra = Template::load(&load_fixture_dir_into_memory("extra_file")).unwrap_err();
    assert_eq!(err_extra.code(), "integrity");
    assert_eq!(err_extra.failing_item(), Some("unlisted.txt"));
}

// ------------------------------------------------------------------ AC-4 (65 MiB manifest, zero blob opens)

struct OversizedManifestSource {
    size: u64,
    list_calls: AtomicUsize,
    blob_opens: AtomicUsize,
}

impl PackageSource for OversizedManifestSource {
    fn handle(&self) -> &str {
        "root:imports/huge_manifest"
    }

    fn list(&self, _limit: usize) -> Result<PackageListing, TemplateError> {
        self.list_calls.fetch_add(1, Ordering::Relaxed);
        Ok(PackageListing::default())
    }

    fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
        if name == MANIFEST_FILE {
            Ok(Box::new(io::repeat(b' ').take(self.size)))
        } else {
            self.blob_opens.fetch_add(1, Ordering::Relaxed);
            Err(TemplateError::NotFound(name.to_string()))
        }
    }
}

#[test]
fn ac4_65_mib_manifest_fails_validation_without_listing_or_reading_blobs() {
    let src = OversizedManifestSource {
        size: 65 * 1024 * 1024,
        list_calls: AtomicUsize::new(0),
        blob_opens: AtomicUsize::new(0),
    };
    let err = Template::load(&src).unwrap_err();
    assert_eq!(err.code(), "validation");
    assert!(err.is_input_limit(), "expected input_limit validation error, got {err}");
    assert_eq!(src.list_calls.load(Ordering::Relaxed), 0);
    assert_eq!(src.blob_opens.load(Ordering::Relaxed), 0);

    // Exact boundary: MAX_MANIFEST_BYTES + 1 byte also rejected immediately.
    let src_edge = OversizedManifestSource {
        size: (MAX_MANIFEST_BYTES as u64) + 1,
        list_calls: AtomicUsize::new(0),
        blob_opens: AtomicUsize::new(0),
    };
    let err_edge = Template::load(&src_edge).unwrap_err();
    assert_eq!(err_edge.code(), "validation");
    assert!(err_edge.is_input_limit());
    assert_eq!(src_edge.list_calls.load(Ordering::Relaxed), 0);
    assert_eq!(src_edge.blob_opens.load(Ordering::Relaxed), 0);
}

// ------------------------------------------------------------------ canonicality & schema validation

#[test]
fn non_canonical_manifest_fails_with_integrity_naming_template_json() {
    let mut with_newline = good_manifest_bytes();
    with_newline.push(b'\n');
    let mem_nl = mem_from_manifest_bytes(with_newline);
    let err_nl = Template::load(&mem_nl).unwrap_err();
    assert_eq!(err_nl.code(), "integrity");
    assert_eq!(err_nl.failing_item(), Some(MANIFEST_FILE));
    assert_eq!(mem_nl.list_calls(), 0);
    assert_eq!(mem_nl.blob_opens(), 0);

    // Leading space before '{' is valid JSON, non-canonical.
    let mut with_space = b" ".to_vec();
    with_space.extend_from_slice(&good_manifest_bytes());
    let mem_sp = mem_from_manifest_bytes(with_space);
    let err_sp = Template::load(&mem_sp).unwrap_err();
    assert_eq!(err_sp.code(), "integrity");
    assert_eq!(err_sp.failing_item(), Some(MANIFEST_FILE));
    assert_eq!(mem_sp.list_calls(), 0);

    // `1.0` for `schema_version` parses as 1, fails RFC 8785 canonicality.
    let text = String::from_utf8(good_manifest_bytes()).unwrap();
    let non_canon_num = text.replacen("\"schema_version\":1", "\"schema_version\":1.0", 1);
    let mem_num = mem_from_manifest_bytes(non_canon_num.into_bytes());
    let err_num = Template::load(&mem_num).unwrap_err();
    assert_eq!(err_num.code(), "integrity");
    assert_eq!(err_num.failing_item(), Some(MANIFEST_FILE));
}

#[test]
fn schema_validation_rejects_bad_manifests_without_reading_blobs() {
    let assert_validation = |bytes: Vec<u8>, case: &str| {
        let mem = mem_from_manifest_bytes(bytes);
        let err = Template::load(&mem).unwrap_err();
        assert_eq!(err.code(), "validation", "case {case}: got {err:?}");
        assert_eq!(mem.list_calls(), 0, "case {case}: list() must not be called");
        assert_eq!(mem.blob_opens(), 0, "case {case}: blobs must not be opened");
    };

    // Parse-level defects.
    assert_validation(vec![0xff, 0xfe, 0x00], "invalid utf-8");
    assert_validation(b"{".to_vec(), "truncated json");
    assert_validation(b"{\"a\":1,\"a\":2}".to_vec(), "duplicate key");
    let mut trailing = good_manifest_bytes();
    trailing.extend_from_slice(b"{}");
    assert_validation(trailing, "trailing garbage");
    assert_validation(b"{\"schema_version\":1e400}".to_vec(), "non-finite number");

    // Depth bomb (> 32).
    let depth_bomb = format!("{}{}", "[".repeat(40), "]".repeat(40));
    assert_validation(depth_bomb.into_bytes(), "depth > 32");

    // Element budget bomb under tighter LoadLimits.
    let arr = format!("[{}]", vec!["0"; 500].join(","));
    let mem_bomb = mem_from_manifest_bytes(arr.into_bytes());
    let err_bomb =
        Template::load_with_limits(&mem_bomb, None, LoadLimits { max_manifest_elements: 100, ..LoadLimits::default() })
            .unwrap_err();
    assert_eq!(err_bomb.code(), "validation");
    assert!(err_bomb.is_input_limit());
    assert_eq!(mem_bomb.list_calls(), 0);

    // Mutate valid manifest object for schema-level tests.
    let mutate = |f: &dyn Fn(&mut BTreeMap<String, CValue>)| -> Vec<u8> {
        let mut m = good_manifest_obj();
        f(&mut m);
        to_canonical_bytes(&CValue::Obj(m)).unwrap()
    };

    assert_validation(
        mutate(&|m| {
            m.insert("schema_version".into(), CValue::Num(2.0));
        }),
        "schema_version=2",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("schema_version".into(), CValue::Str("1".into()));
        }),
        "schema_version str",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("schema_version".into(), CValue::Num(1.5));
        }),
        "schema_version float",
    );
    assert_validation(
        mutate(&|m| {
            m.remove("blobs");
        }),
        "missing blobs",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("extra_field".into(), CValue::Null);
        }),
        "unknown field",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("label".into(), CValue::Str(String::new()));
        }),
        "empty label",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("label".into(), CValue::Str("a".repeat(257)));
        }),
        "label > 256",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("label".into(), CValue::Str("bad\x07label".into()));
        }),
        "control in label",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("label".into(), CValue::Str("bad\u{202E}bidi".into()));
        }),
        "bidi in label",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("label".into(), CValue::Str("e\u{0301}".into()));
        }),
        "NFD label",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("created".into(), CValue::Str("2023-02-29T00:00:00Z".into()));
        }),
        "non-leap Feb 29",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("created".into(), CValue::Str("2026-12-14T00:00:00+00:00".into()));
        }),
        "non-Z offset",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("source_project_digest".into(), CValue::Str("sha256:AAAA".into()));
        }),
        "bad source digest",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("plan".into(), CValue::Arr(Vec::new()));
        }),
        "plan not object",
    );
    assert_validation(
        mutate(&|m| {
            m.insert("settings".into(), CValue::Obj(BTreeMap::from([("BadKey".into(), CValue::Bool(true))])));
        }),
        "bad setting key",
    );
    assert_validation(
        mutate(&|m| {
            let d = Digest::TOMBSTONE.to_string();
            m.insert("blobs".into(), CValue::Arr(vec![CValue::Str(d.clone()), CValue::Str(d)]));
        }),
        "duplicate blob digest",
    );
    assert_validation(
        mutate(&|m| {
            let mut blobs = match m.get("blobs").unwrap().clone() {
                CValue::Arr(a) => a,
                _ => unreachable!(),
            };
            blobs.reverse();
            m.insert("blobs".into(), CValue::Arr(blobs));
        }),
        "unsorted blobs",
    );

    // Element reserved type `project.foo` and orphan group.
    assert_validation(
        mutate(&|m| {
            if let Some(CValue::Arr(els)) = m.get_mut("elements") {
                if let CValue::Obj(e0) = &mut els[0] {
                    e0.insert("type".into(), CValue::Str("project.internal".into()));
                }
            }
        }),
        "reserved project.* type",
    );
    assert_validation(
        mutate(&|m| {
            if let Some(CValue::Arr(els)) = m.get_mut("elements") {
                if let CValue::Obj(e0) = &mut els[0] {
                    e0.insert("group".into(), CValue::Str("01900000-0000-7000-8000-000000009999".into()));
                }
            }
        }),
        "orphan element group",
    );

    // Tags: unknown element target, unsorted tags, non-NFC tag.
    assert_validation(
        mutate(&|m| {
            if let Some(CValue::Obj(tags)) = m.get_mut("tags") {
                tags.insert("01900000-0000-7000-8000-000000009999".into(), CValue::Arr(vec![CValue::Str("ok".into())]));
            }
        }),
        "tags unknown element",
    );
    assert_validation(
        mutate(&|m| {
            if let Some(CValue::Obj(tags)) = m.get_mut("tags") {
                tags.insert("project".into(), CValue::Arr(vec![CValue::Str("z".into()), CValue::Str("a".into())]));
            }
        }),
        "unsorted tags",
    );
    assert_validation(
        mutate(&|m| {
            if let Some(CValue::Obj(tags)) = m.get_mut("tags") {
                tags.insert("project".into(), CValue::Arr(vec![CValue::Str("e\u{0301}".into())]));
            }
        }),
        "non-NFC tag",
    );

    // Metadata: bad key and value > 4096 bytes.
    assert_validation(
        mutate(&|m| {
            if let Some(CValue::Obj(meta)) = m.get_mut("metadata") {
                meta.insert(
                    "project".into(),
                    CValue::Obj(BTreeMap::from([("Bad Key".into(), CValue::Str("v".into()))])),
                );
            }
        }),
        "bad meta key",
    );
    assert_validation(
        mutate(&|m| {
            if let Some(CValue::Obj(meta)) = m.get_mut("metadata") {
                meta.insert(
                    "project".into(),
                    CValue::Obj(BTreeMap::from([("note".into(), CValue::Str("x".repeat(4097)))])),
                );
            }
        }),
        "meta value > 4096B",
    );
}

#[test]
fn group_hierarchy_cycles_and_depth_bounds_are_enforced() {
    let base = Template::load(&load_fixture_dir_into_memory("good")).unwrap().manifest;

    // 2-node cycle.
    let g1 = Uuid::parse("01900000-0000-7000-8000-000000000001").unwrap();
    let g2 = Uuid::parse("01900000-0000-7000-8000-000000000002").unwrap();
    let mut cyclic = base.clone();
    cyclic.elements.clear();
    cyclic.tags.clear();
    cyclic.metadata.clear();
    cyclic.blobs.clear();
    cyclic.groups = vec![
        GroupDef { id: g1, name: Untrusted::new("A".into()), parent: Some(g2) },
        GroupDef { id: g2, name: Untrusted::new("B".into()), parent: Some(g1) },
    ];
    let err_cyc = cyclic.validate().unwrap_err();
    assert_eq!(err_cyc.code(), "validation");

    // Depth 64 succeeds; depth 65 fails.
    let make_chain = |depth: usize| -> Vec<GroupDef> {
        let mut out = Vec::with_capacity(depth + 1);
        let mut prev: Option<Uuid> = None;
        for i in 0..=depth {
            let id = Uuid::parse(&format!("01900000-0000-7000-8000-{i:012x}")).unwrap();
            out.push(GroupDef { id, name: Untrusted::new(format!("G{i}")), parent: prev });
            prev = Some(id);
        }
        out
    };

    let mut deep_ok = cyclic.clone();
    deep_ok.groups = make_chain(MAX_GROUP_DEPTH);
    assert!(deep_ok.validate().is_ok());
    let canon = deep_ok.to_canonical_bytes().unwrap();
    assert!(TemplateManifest::parse_canonical(&canon).is_ok());

    let mut deep_bad = cyclic;
    deep_bad.groups = make_chain(MAX_GROUP_DEPTH + 1);
    assert_eq!(deep_bad.validate().unwrap_err().code(), "validation");
}

#[test]
fn rfc3339_utc_validation_checks_calendar_and_leap_years() {
    for good in
        ["2026-12-14T00:00:00Z", "2024-02-29T23:59:59Z", "2000-02-29T12:34:56.123456789Z", "1970-01-01T00:00:00.5Z"]
    {
        assert!(validate_rfc3339_utc(good).is_ok(), "should accept {good}");
    }
    for bad in [
        "",
        "2026-12-14 00:00:00Z",
        "2026-12-14T00:00:00+00:00",
        "2026-12-14T00:00:00z",
        "2023-02-29T00:00:00Z",
        "1900-02-29T00:00:00Z",
        "2026-04-31T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-00-10T00:00:00Z",
        "2026-01-00T00:00:00Z",
        "2026-01-01T24:00:00Z",
        "2026-01-01T00:60:00Z",
        "2026-01-01T00:00:60Z",
        "2026-01-01T00:00:00.Z",
        "2026-01-01T00:00:00.1234567890Z",
    ] {
        assert_eq!(validate_rfc3339_utc(bad).unwrap_err().code(), "validation", "should reject {bad}");
    }
}

// ------------------------------------------------------------------ listing anomalies & streaming resilience

#[test]
fn unnamed_non_file_and_unsorted_entries_fail_closed_deterministically() {
    let mut with_unnamed = load_fixture_dir_into_memory("good");
    with_unnamed.set_unnamed(2);
    let err_u = Template::load(&with_unnamed).unwrap_err();
    assert_eq!(err_u.code(), "integrity");
    assert_eq!(err_u.failing_item(), Some(UNNAMED_ENTRY_LABEL));

    let mut with_subdir = load_fixture_dir_into_memory("good");
    with_subdir.insert_non_file("subdir", PackageEntryKind::Folder);
    let err_d = Template::load(&with_subdir).unwrap_err();
    assert_eq!(err_d.code(), "integrity");
    assert_eq!(err_d.failing_item(), Some("subdir"));

    // Custom source returning entries out of order with two extras -> picks smallest UTF-8 name.
    struct UnsortedSource {
        inner: MemoryPackageSource,
    }
    impl PackageSource for UnsortedSource {
        fn handle(&self) -> &str {
            self.inner.handle()
        }
        fn list(&self, limit: usize) -> Result<PackageListing, TemplateError> {
            let mut l = self.inner.list(limit)?;
            l.entries.push(PackageEntry { name: Untrusted::new("z_extra".into()), kind: PackageEntryKind::File });
            l.entries.push(PackageEntry { name: Untrusted::new("a_extra".into()), kind: PackageEntryKind::File });
            l.entries.reverse();
            Ok(l)
        }
        fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
            self.inner.open_file(name)
        }
    }
    let unsorted = UnsortedSource { inner: load_fixture_dir_into_memory("good") };
    let err_ord = Template::load(&unsorted).unwrap_err();
    assert_eq!(err_ord.code(), "integrity");
    assert_eq!(err_ord.failing_item(), Some("a_extra"));
}

#[test]
fn streaming_verification_retries_interrupted_and_enforces_max_blob_bytes() {
    // 1) Interrupted reader yielding 1 byte every other call still verifies 100%.
    struct FlakyReader {
        data: Vec<u8>,
        pos: usize,
        flip: bool,
    }
    impl Read for FlakyReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.flip = !self.flip;
            if self.flip {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "simulated EINTR"));
            }
            if self.pos >= self.data.len() || buf.is_empty() {
                return Ok(0);
            }
            buf[0] = self.data[self.pos];
            self.pos += 1;
            Ok(1)
        }
    }

    struct FlakySource {
        inner: MemoryPackageSource,
        manifest: Vec<u8>,
        blob_bytes: Vec<u8>,
        blob_hex: String,
    }
    impl PackageSource for FlakySource {
        fn handle(&self) -> &str {
            self.inner.handle()
        }
        fn list(&self, limit: usize) -> Result<PackageListing, TemplateError> {
            self.inner.list(limit)
        }
        fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
            if name == MANIFEST_FILE {
                Ok(Box::new(FlakyReader { data: self.manifest.clone(), pos: 0, flip: false }))
            } else if name == self.blob_hex {
                Ok(Box::new(FlakyReader { data: self.blob_bytes.clone(), pos: 0, flip: false }))
            } else {
                self.inner.open_file(name)
            }
        }
    }

    let payload = b"streaming-interrupted-test-payload-0123456789".to_vec();
    let mut h = Sha256Hasher::new();
    h.update(&payload);
    let blob_digest = Digest::from_bytes(h.finalize_bytes());
    let mut m = Template::load(&load_fixture_dir_into_memory("good")).unwrap().manifest;
    m.blobs = vec![blob_digest];
    let manifest_bytes = m.to_canonical_bytes().unwrap();

    let mut mem = MemoryPackageSource::new("root:imports/flaky");
    mem.insert_file(MANIFEST_FILE, manifest_bytes.clone());
    mem.insert_file(blob_filename(&blob_digest), payload.clone());

    let flaky = FlakySource {
        inner: mem,
        manifest: manifest_bytes.clone(),
        blob_bytes: payload,
        blob_hex: blob_filename(&blob_digest).to_string(),
    };
    let loaded = Template::load(&flaky).unwrap();
    assert_eq!(loaded.id, m.id().unwrap());

    // 2) Infinite sparse blob fails boundedly in O(1) RAM at `max_blob_bytes`.
    struct InfiniteBlobSource {
        manifest: Vec<u8>,
        blob_hex: String,
    }
    impl PackageSource for InfiniteBlobSource {
        fn handle(&self) -> &str {
            "root:imports/sparse"
        }
        fn list(&self, _limit: usize) -> Result<PackageListing, TemplateError> {
            let mut entries = vec![
                PackageEntry { name: Untrusted::new(self.blob_hex.clone()), kind: PackageEntryKind::File },
                PackageEntry { name: Untrusted::new(MANIFEST_FILE.to_string()), kind: PackageEntryKind::File },
            ];
            entries.sort_by(|a, b| a.name.as_untrusted_str().cmp(b.name.as_untrusted_str()));
            Ok(PackageListing { entries, unnamed: 0 })
        }
        fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
            if name == MANIFEST_FILE {
                Ok(Box::new(Cursor::new(self.manifest.clone())))
            } else if name == self.blob_hex {
                Ok(Box::new(io::repeat(0xAA)))
            } else {
                Err(TemplateError::NotFound(name.to_string()))
            }
        }
    }
    let inf = InfiniteBlobSource { manifest: manifest_bytes, blob_hex: blob_filename(&blob_digest).to_string() };
    let err_cap =
        Template::load_with_limits(&inf, None, LoadLimits { max_blob_bytes: 128 * 1024, ..LoadLimits::default() })
            .unwrap_err();
    assert_eq!(err_cap.code(), "integrity");
    assert_eq!(err_cap.failing_item(), Some(blob_filename(&blob_digest)));
}

#[test]
fn streaming_large_8_mib_blob_verifies_in_o1_ram() {
    let size: u64 = 8 * 1024 * 1024;
    let mut h = Sha256Hasher::new();
    let block = [0x5Au8; 64 * 1024];
    for _ in 0..(size / (block.len() as u64)) {
        h.update(&block);
    }
    let blob_digest = Digest::from_bytes(h.finalize_bytes());

    let mut m = Template::load(&load_fixture_dir_into_memory("good")).unwrap().manifest;
    m.blobs = vec![blob_digest];
    let manifest_bytes = m.to_canonical_bytes().unwrap();

    struct LargeStreamSource {
        manifest: Vec<u8>,
        blob_hex: String,
        size: u64,
    }
    impl PackageSource for LargeStreamSource {
        fn handle(&self) -> &str {
            "root:imports/large8m"
        }
        fn list(&self, _limit: usize) -> Result<PackageListing, TemplateError> {
            let mut entries = vec![
                PackageEntry { name: Untrusted::new(self.blob_hex.clone()), kind: PackageEntryKind::File },
                PackageEntry { name: Untrusted::new(MANIFEST_FILE.to_string()), kind: PackageEntryKind::File },
            ];
            entries.sort_by(|a, b| a.name.as_untrusted_str().cmp(b.name.as_untrusted_str()));
            Ok(PackageListing { entries, unnamed: 0 })
        }
        fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
            if name == MANIFEST_FILE {
                Ok(Box::new(Cursor::new(self.manifest.clone())))
            } else if name == self.blob_hex {
                Ok(Box::new(io::repeat(0x5A).take(self.size)))
            } else {
                Err(TemplateError::NotFound(name.to_string()))
            }
        }
    }

    let src = LargeStreamSource { manifest: manifest_bytes, blob_hex: blob_filename(&blob_digest).to_string(), size };
    let tpl = Template::load(&src).unwrap();
    assert_eq!(tpl.id, m.id().unwrap());
}

// ------------------------------------------------------------------ probe_summary & sort_summaries

#[test]
fn probe_summary_and_sort_summaries_obey_req_005() {
    let good = Template::probe_summary(&load_fixture_dir_into_memory("good")).unwrap();
    assert_eq!(good.status, TemplateStatus::Valid);
    assert_eq!(good.id, Some(expected_fixture_id()));
    assert_eq!(good.label.as_ref().map(Untrusted::as_untrusted_str), Some("Bracket Datum-A Inspection Template"));
    assert_eq!(good.created.as_deref(), Some("2026-12-14T00:00:00Z"));
    assert!(good.error.is_none());

    // bad_blob keeps id, label, created while marking status Invalid with diagnostic.
    let bad = Template::probe_summary(&load_fixture_dir_into_memory("bad_blob")).unwrap();
    assert_eq!(bad.status, TemplateStatus::Invalid);
    assert_eq!(bad.id, Some(expected_fixture_id()));
    assert_eq!(bad.label, good.label);
    assert_eq!(bad.created, good.created);
    assert!(bad.error.as_ref().unwrap().as_untrusted_str().starts_with("integrity:"));

    // Non-template folder (no template.json) returns None.
    let mut non_tpl = MemoryPackageSource::new("root:imports/notes");
    non_tpl.insert_file("readme.txt", b"not a template".to_vec());
    assert!(Template::probe_summary(&non_tpl).is_none());

    // Corrupted template.json returns Invalid with None metadata.
    let broken = Template::probe_summary(&mem_from_manifest_bytes(b"not json".to_vec())).unwrap();
    assert_eq!(broken.status, TemplateStatus::Invalid);
    assert!(broken.id.is_none());
    assert!(broken.label.is_none());
    assert!(broken.created.is_none());

    // Deterministic sorting: label -> id -> handle; None labels last by handle.
    let d_low = Digest::from_bytes([0x11; 32]);
    let d_high = Digest::from_bytes([0x22; 32]);
    let mut list = vec![
        TemplateSummary {
            handle: Untrusted::new("root:r/z_broken".into()),
            id: None,
            label: None,
            created: None,
            status: TemplateStatus::Invalid,
            error: Some(Untrusted::new("validation: bad".into())),
        },
        TemplateSummary {
            handle: Untrusted::new("root:r/b_high".into()),
            id: Some(d_high),
            label: Some(Untrusted::new("Beta".into())),
            created: Some("2026-12-14T00:00:00Z".into()),
            status: TemplateStatus::Valid,
            error: None,
        },
        TemplateSummary {
            handle: Untrusted::new("root:r/a_broken".into()),
            id: None,
            label: None,
            created: None,
            status: TemplateStatus::Invalid,
            error: Some(Untrusted::new("validation: bad".into())),
        },
        TemplateSummary {
            handle: Untrusted::new("root:r/alpha".into()),
            id: Some(d_high),
            label: Some(Untrusted::new("Alpha".into())),
            created: Some("2026-12-14T00:00:00Z".into()),
            status: TemplateStatus::Valid,
            error: None,
        },
        TemplateSummary {
            handle: Untrusted::new("root:r/b_low".into()),
            id: Some(d_low),
            label: Some(Untrusted::new("Beta".into())),
            created: Some("2026-12-14T00:00:00Z".into()),
            status: TemplateStatus::Valid,
            error: None,
        },
    ];
    sort_summaries(&mut list);
    let handles: Vec<&str> = list.iter().map(|s| s.handle.as_untrusted_str()).collect();
    assert_eq!(handles, ["root:r/alpha", "root:r/b_low", "root:r/b_high", "root:r/a_broken", "root:r/z_broken"]);
}

// ------------------------------------------------------------------ Wave 2 security & hardening regressions

#[test]
fn load_limits_clamped_enforces_all_ceilings_and_depth_32_boundary() {
    let huge = LoadLimits {
        max_manifest_bytes: usize::MAX,
        max_manifest_depth: usize::MAX,
        max_manifest_elements: usize::MAX,
        max_package_entries: usize::MAX,
        max_blob_bytes: u64::MAX,
        max_package_bytes: u64::MAX,
    };
    assert_eq!(huge.clamped(), LoadLimits::default());
    assert_eq!(huge.clamped().max_blob_bytes, MAX_BLOB_BYTES);

    let tight = LoadLimits {
        max_manifest_bytes: 128,
        max_manifest_depth: 8,
        max_manifest_elements: 64,
        max_package_entries: 4,
        max_blob_bytes: 4096,
        max_package_bytes: 8192,
    };
    assert_eq!(tight.clamped(), tight);

    fn nested_arrays(levels: usize) -> CValue {
        let mut v = CValue::Num(1.0);
        for _ in 0..levels {
            v = CValue::Arr(vec![v]);
        }
        v
    }

    // Even when a caller passes `max_manifest_depth: usize::MAX`, `MAX_MANIFEST_DEPTH = 32` holds
    // across `plan`, `elements[*].parameters`, and `settings` (depth 32 ok, depth 33 rejected).
    let max_depth_limits = LoadLimits { max_manifest_depth: usize::MAX, ..LoadLimits::default() };

    // 1) `plan`: root obj (1) -> `plan` obj (2) -> 30 nested arrays = depth 32; 31 = depth 33.
    let mut plan_32 = good_manifest_obj();
    plan_32.insert("plan".into(), CValue::Obj(BTreeMap::from([("nest".into(), nested_arrays(30))])));
    let plan_32_bytes = to_canonical_bytes(&CValue::Obj(plan_32)).unwrap();
    assert!(TemplateManifest::parse_canonical_with_limits(&plan_32_bytes, max_depth_limits).is_ok());

    let mut plan_33 = good_manifest_obj();
    plan_33.insert("plan".into(), CValue::Obj(BTreeMap::from([("nest".into(), nested_arrays(31))])));
    let plan_33_bytes = to_canonical_bytes(&CValue::Obj(plan_33)).unwrap();
    let err_plan = TemplateManifest::parse_canonical_with_limits(&plan_33_bytes, max_depth_limits).unwrap_err();
    assert_eq!(err_plan.code(), "validation");
    assert!(err_plan.is_input_limit());

    // 2) `elements[0].parameters`: root (1) -> elements arr (2) -> elem obj (3) -> params obj (4) -> 28 arrays = 32; 29 = 33.
    let build_param_depth = |levels: usize| -> Vec<u8> {
        let mut m = good_manifest_obj();
        if let Some(CValue::Arr(els)) = m.get_mut("elements") {
            if let CValue::Obj(e0) = &mut els[0] {
                e0.insert("parameters".into(), CValue::Obj(BTreeMap::from([("nest".into(), nested_arrays(levels))])));
            }
        }
        to_canonical_bytes(&CValue::Obj(m)).unwrap()
    };
    assert!(TemplateManifest::parse_canonical_with_limits(&build_param_depth(28), max_depth_limits).is_ok());
    let err_param =
        TemplateManifest::parse_canonical_with_limits(&build_param_depth(29), max_depth_limits).unwrap_err();
    assert_eq!(err_param.code(), "validation");
    assert!(err_param.is_input_limit());

    // 3) `settings`: root (1) -> settings obj (2) -> 30 nested arrays = 32; 31 = 33.
    let mut set_32 = good_manifest_obj();
    set_32.insert("settings".into(), CValue::Obj(BTreeMap::from([("test.nest".into(), nested_arrays(30))])));
    let set_32_bytes = to_canonical_bytes(&CValue::Obj(set_32)).unwrap();
    assert!(TemplateManifest::parse_canonical_with_limits(&set_32_bytes, max_depth_limits).is_ok());

    let mut set_33 = good_manifest_obj();
    set_33.insert("settings".into(), CValue::Obj(BTreeMap::from([("test.nest".into(), nested_arrays(31))])));
    let set_33_bytes = to_canonical_bytes(&CValue::Obj(set_33)).unwrap();
    let err_set = TemplateManifest::parse_canonical_with_limits(&set_33_bytes, max_depth_limits).unwrap_err();
    assert_eq!(err_set.code(), "validation");
    assert!(err_set.is_input_limit());

    // Exact blob byte boundary (4096 ok, 4095 integrity error) and u64::MAX clamping.
    let payload = vec![0x42u8; 4096];
    let mut h = Sha256Hasher::new();
    h.update(&payload);
    let d = Digest::from_bytes(h.finalize_bytes());
    let mut m = Template::load(&load_fixture_dir_into_memory("good")).unwrap().manifest;
    m.blobs = vec![d];
    let mut mem = MemoryPackageSource::new("root:imports/blob_cap");
    mem.insert_file(MANIFEST_FILE, m.to_canonical_bytes().unwrap());
    mem.insert_file(blob_filename(&d), payload);
    assert!(
        Template::load_with_limits(&mem, None, LoadLimits { max_blob_bytes: 4096, ..LoadLimits::default() }).is_ok()
    );
    assert!(Template::load_with_limits(&mem, None, LoadLimits { max_blob_bytes: u64::MAX, ..LoadLimits::default() })
        .is_ok());
    let err_4095 = Template::load_with_limits(&mem, None, LoadLimits { max_blob_bytes: 4095, ..LoadLimits::default() })
        .unwrap_err();
    assert_eq!(err_4095.code(), "integrity");
    assert_eq!(err_4095.failing_item(), Some(blob_filename(&d)));
}

#[test]
fn duplicate_key_and_summary_error_truncation_block_memory_amplification() {
    // Exact boundary and multi-byte UTF-8 char-boundary checks on `truncate_summary_error`.
    let exact = "a".repeat(MAX_SUMMARY_ERROR_CHARS);
    assert_eq!(truncate_summary_error(&exact), exact);

    let over_one = "a".repeat(MAX_SUMMARY_ERROR_CHARS + 1);
    let trunc_one = truncate_summary_error(&over_one);
    assert_eq!(trunc_one.chars().count(), MAX_SUMMARY_ERROR_CHARS);
    assert!(trunc_one.ends_with("\u{2026}[truncated]"));

    for sample in ["€".repeat(3_000), "\u{0080}".repeat(5_000), "😀".repeat(2_500)] {
        let out = truncate_summary_error(&sample);
        assert_eq!(out.chars().count(), MAX_SUMMARY_ERROR_CHARS);
        assert!(out.ends_with("\u{2026}[truncated]"));
    }

    // 128 KiB+ duplicate-key manifest filled with `U+0080` (each 2 bytes UTF-8, 6+ bytes Debug).
    let huge_key = "\u{0080}".repeat(65_536);
    let raw = format!("{{\"{huge_key}\":1,\"{huge_key}\":2}}").into_bytes();
    assert!(raw.len() > 256 * 1024);

    let err = TemplateManifest::parse_canonical(&raw).unwrap_err();
    assert_eq!(err.code(), "validation");
    assert!(
        err.to_string().chars().count() <= MAX_SUMMARY_ERROR_CHARS,
        "parse_canonical error too long: {} chars",
        err.to_string().chars().count()
    );

    let mem = mem_from_manifest_bytes(raw);
    let summary = Template::probe_summary(&mem).unwrap();
    assert_eq!(summary.status, TemplateStatus::Invalid);
    let summary_err = summary.error.unwrap();
    assert!(
        summary_err.as_untrusted_str().chars().count() <= MAX_SUMMARY_ERROR_CHARS,
        "probe_summary error too long: {} chars",
        summary_err.as_untrusted_str().chars().count()
    );

    // Even a custom PackageSource returning a huge error string is bounded in `TemplateSummary.error`.
    struct VerboseErrorSource;
    impl PackageSource for VerboseErrorSource {
        fn handle(&self) -> &str {
            "root:imports/verbose_err"
        }
        fn list(&self, _limit: usize) -> Result<PackageListing, TemplateError> {
            Ok(PackageListing::default())
        }
        fn open_file(&self, _name: &str) -> Result<Box<dyn Read>, TemplateError> {
            Err(TemplateError::Io("€".repeat(10_000)))
        }
    }
    let verbose = Template::probe_summary(&VerboseErrorSource).unwrap();
    assert_eq!(verbose.status, TemplateStatus::Invalid);
    let v_err = verbose.error.unwrap();
    assert_eq!(v_err.as_untrusted_str().chars().count(), MAX_SUMMARY_ERROR_CHARS);
    assert!(v_err.as_untrusted_str().ends_with("\u{2026}[truncated]"));
}

#[test]
fn strict_uuid_validation_rejects_uppercase_nil_max_and_case_collisions() {
    let assert_val_both = |val: CValue, case: &str| {
        let err_fv = TemplateManifest::from_value(&val).unwrap_err();
        assert_eq!(err_fv.code(), "validation", "from_value case {case}: got {err_fv:?}");
        let raw = to_canonical_bytes(&val).unwrap();
        let err_pc = TemplateManifest::parse_canonical(&raw).unwrap_err();
        assert_eq!(err_pc.code(), "validation", "parse_canonical case {case}: got {err_pc:?}");
    };

    // Uppercase UUIDs in groups (id, parent), elements (id, group), tags, and metadata.
    let good_tpl = Template::load(&load_fixture_dir_into_memory("good")).unwrap().manifest;
    let elem0_lower = good_tpl.elements[0].id.to_string();
    let elem0_upper = elem0_lower.to_ascii_uppercase();
    let grp0_upper = good_tpl.groups[0].id.to_string().to_ascii_uppercase();
    let grp1_upper = good_tpl.groups[1].id.to_string().to_ascii_uppercase();

    // 1) Uppercase group.id
    {
        let mut m = good_manifest_obj();
        if let Some(CValue::Arr(groups)) = m.get_mut("groups") {
            if let CValue::Obj(g0) = &mut groups[0] {
                g0.insert("id".into(), CValue::Str(grp0_upper.clone()));
            }
        }
        assert_val_both(CValue::Obj(m), "uppercase groups[0].id");
    }
    // 2) Uppercase group.parent
    {
        let mut m = good_manifest_obj();
        if let Some(CValue::Arr(groups)) = m.get_mut("groups") {
            if let CValue::Obj(g1) = &mut groups[1] {
                g1.insert("parent".into(), CValue::Str(grp0_upper.clone()));
            }
        }
        assert_val_both(CValue::Obj(m), "uppercase groups[1].parent");
    }
    // 3) Uppercase element.id
    {
        let mut m = good_manifest_obj();
        if let Some(CValue::Arr(els)) = m.get_mut("elements") {
            if let CValue::Obj(e0) = &mut els[0] {
                e0.insert("id".into(), CValue::Str(elem0_upper.clone()));
            }
        }
        assert_val_both(CValue::Obj(m), "uppercase elements[0].id");
    }
    // 4) Uppercase element.group
    {
        let mut m = good_manifest_obj();
        if let Some(CValue::Arr(els)) = m.get_mut("elements") {
            if let CValue::Obj(e0) = &mut els[0] {
                e0.insert("group".into(), CValue::Str(grp1_upper));
            }
        }
        assert_val_both(CValue::Obj(m), "uppercase elements[0].group");
    }
    // 5) Single uppercase UUID key in tags
    {
        let mut m = good_manifest_obj();
        if let Some(CValue::Obj(tags)) = m.get_mut("tags") {
            tags.remove(&elem0_lower);
            tags.insert(elem0_upper.clone(), CValue::Arr(vec![CValue::Str("datum".into())]));
        }
        assert_val_both(CValue::Obj(m), "uppercase tags target");
    }
    // 6) Single uppercase UUID key in metadata
    {
        let mut m = good_manifest_obj();
        if let Some(CValue::Obj(meta)) = m.get_mut("metadata") {
            meta.remove(&elem0_lower);
            meta.insert(
                elem0_upper.clone(),
                CValue::Obj(BTreeMap::from([("datum.letter".into(), CValue::Str("A".into()))])),
            );
        }
        assert_val_both(CValue::Obj(m), "uppercase metadata target");
    }
    // 7) Colliding lowercase + uppercase UUID keys in tags (must NOT silently drop!)
    {
        let mut m = good_manifest_obj();
        if let Some(CValue::Obj(tags)) = m.get_mut("tags") {
            tags.insert(elem0_upper.clone(), CValue::Arr(vec![CValue::Str("extra".into())]));
        }
        assert_val_both(CValue::Obj(m), "colliding lower+upper tags target");
    }
    // 8) Colliding lowercase + uppercase UUID keys in metadata (must NOT silently drop!)
    {
        let mut m = good_manifest_obj();
        if let Some(CValue::Obj(meta)) = m.get_mut("metadata") {
            meta.insert(elem0_upper, CValue::Obj(BTreeMap::from([("k".into(), CValue::Str("v".into()))])));
        }
        assert_val_both(CValue::Obj(m), "colliding lower+upper metadata target");
    }

    // Uuid::NIL and Uuid::MAX rejected by BOTH `validate()` and `parse_canonical()`.
    for (bad_uuid, label) in [(Uuid::NIL, "NIL"), (Uuid::MAX, "MAX")] {
        // Group ID = NIL/MAX
        let mut m_grp = good_tpl.clone();
        m_grp.elements.clear();
        m_grp.tags.clear();
        m_grp.metadata.clear();
        m_grp.blobs.clear();
        m_grp.groups = vec![GroupDef { id: bad_uuid, name: Untrusted::new("Root".into()), parent: None }];
        assert_eq!(m_grp.validate().unwrap_err().code(), "validation", "validate group {label}");
        let raw_grp = to_canonical_bytes(&m_grp.to_value()).unwrap();
        assert_eq!(
            TemplateManifest::parse_canonical(&raw_grp).unwrap_err().code(),
            "validation",
            "parse group {label}"
        );

        // Element ID = NIL/MAX
        let mut m_el = good_tpl.clone();
        m_el.tags.clear();
        m_el.metadata.clear();
        m_el.blobs.clear();
        m_el.elements[0].id = bad_uuid;
        assert_eq!(m_el.validate().unwrap_err().code(), "validation", "validate element {label}");
        let raw_el = to_canonical_bytes(&m_el.to_value()).unwrap();
        assert_eq!(
            TemplateManifest::parse_canonical(&raw_el).unwrap_err().code(),
            "validation",
            "parse element {label}"
        );

        // Element group = NIL/MAX
        let mut m_eg = good_tpl.clone();
        m_eg.elements[0].group = bad_uuid;
        assert_eq!(m_eg.validate().unwrap_err().code(), "validation", "validate element.group {label}");

        // Group parent = NIL/MAX
        let mut m_gp = good_tpl.clone();
        m_gp.groups[1].parent = Some(bad_uuid);
        assert_eq!(m_gp.validate().unwrap_err().code(), "validation", "validate group.parent {label}");

        // Tags & metadata targeting NIL/MAX
        let mut m_tag = good_tpl.clone();
        m_tag.tags.insert(MetaTarget::Element(bad_uuid), std::collections::BTreeSet::from([Tag::parse("ok").unwrap()]));
        assert_eq!(m_tag.validate().unwrap_err().code(), "validation", "validate tags {label}");

        let mut m_meta = good_tpl.clone();
        m_meta.metadata.insert(MetaTarget::Element(bad_uuid), BTreeMap::new());
        assert_eq!(m_meta.validate().unwrap_err().code(), "validation", "validate metadata {label}");
    }
    let _ = (ElementDef::to_value, LIST_TEMPLATES);
}

#[test]
fn probe_summary_skips_plain_folders_without_listing_and_load_rechecks_listing_count() {
    // Hardening #1: Plain non-template folder with > max_package_entries files returns None
    // from `probe_summary_with_limits` with ZERO `list()` calls!
    let mut big_plain = MemoryPackageSource::new("root:imports/big_plain");
    for i in 0..10 {
        big_plain.insert_file(format!("part_{i}.step"), b"CAD".to_vec());
    }
    let res =
        Template::probe_summary_with_limits(&big_plain, LoadLimits { max_package_entries: 5, ..LoadLimits::default() });
    assert!(res.is_none(), "plain non-template folder must return None, got {res:?}");
    assert_eq!(big_plain.list_calls(), 0, "probe_summary must not scan non-template folders on NotFound");

    // Hardening #2: Buggy PackageSource ignoring `limit` is caught by `load_inner` post-list re-check.
    struct OverLimitSource {
        manifest: Vec<u8>,
        extra_count: usize,
        unnamed: usize,
    }
    impl PackageSource for OverLimitSource {
        fn handle(&self) -> &str {
            "root:imports/buggy_limit"
        }
        fn list(&self, _limit: usize) -> Result<PackageListing, TemplateError> {
            let mut entries =
                vec![PackageEntry { name: Untrusted::new(MANIFEST_FILE.into()), kind: PackageEntryKind::File }];
            for i in 0..self.extra_count {
                entries.push(PackageEntry { name: Untrusted::new(format!("extra_{i}")), kind: PackageEntryKind::File });
            }
            Ok(PackageListing { entries, unnamed: self.unnamed })
        }
        fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
            if name == MANIFEST_FILE {
                Ok(Box::new(Cursor::new(self.manifest.clone())))
            } else {
                Err(TemplateError::NotFound(name.to_string()))
            }
        }
    }

    let mut m = Template::load(&load_fixture_dir_into_memory("good")).unwrap().manifest;
    m.blobs.clear();
    let manifest_bytes = m.to_canonical_bytes().unwrap();

    let buggy_named = OverLimitSource { manifest: manifest_bytes.clone(), extra_count: 9, unnamed: 0 };
    let err_named =
        Template::load_with_limits(&buggy_named, None, LoadLimits { max_package_entries: 5, ..LoadLimits::default() })
            .unwrap_err();
    assert_eq!(err_named.code(), "validation");
    assert!(err_named.is_input_limit(), "expected input_limit validation error, got {err_named}");

    let buggy_unnamed = OverLimitSource { manifest: manifest_bytes, extra_count: 1, unnamed: 4 };
    let err_unnamed = Template::load_with_limits(
        &buggy_unnamed,
        None,
        LoadLimits { max_package_entries: 5, ..LoadLimits::default() },
    )
    .unwrap_err();
    assert_eq!(err_unnamed.code(), "validation");
    assert!(err_unnamed.is_input_limit(), "expected input_limit validation error, got {err_unnamed}");
}

/// A package whose blobs are streams of zeros, as long as `sizes` says; counts what is read.
struct ZeroBlobs {
    manifest: Vec<u8>,
    sizes: BTreeMap<String, u64>,
    read: std::rc::Rc<std::cell::Cell<u64>>,
}

struct Counted(io::Take<io::Repeat>, std::rc::Rc<std::cell::Cell<u64>>);

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.set(self.1.get() + n as u64);
        Ok(n)
    }
}

impl PackageSource for ZeroBlobs {
    fn handle(&self) -> &str {
        "root:in/zeros"
    }
    fn list(&self, _limit: usize) -> Result<PackageListing, TemplateError> {
        let names = self.sizes.keys().cloned().chain([MANIFEST_FILE.to_string()]);
        let entry = |name| PackageEntry { name: Untrusted::new(name), kind: PackageEntryKind::File };
        Ok(PackageListing { entries: names.map(entry).collect(), unnamed: 0 })
    }
    fn open_file(&self, name: &str) -> Result<Box<dyn Read>, TemplateError> {
        if name == MANIFEST_FILE {
            return Ok(Box::new(Cursor::new(self.manifest.clone())));
        }
        let size = self.sizes.get(name).ok_or_else(|| TemplateError::NotFound(name.to_string()))?;
        Ok(Box::new(Counted(io::repeat(0).take(*size), std::rc::Rc::clone(&self.read))))
    }
}

fn zero_blobs(sizes: &[u64]) -> ZeroBlobs {
    let mut blobs: Vec<(Digest, u64)> = sizes
        .iter()
        .map(|size| {
            let mut h = Sha256Hasher::new();
            h.update(&vec![0; usize::try_from(*size).unwrap()]);
            (Digest::from_bytes(h.finalize_bytes()), *size)
        })
        .collect();
    blobs.sort();
    let mut manifest = Template::load(&load_fixture_dir_into_memory("good")).unwrap().manifest;
    manifest.blobs = blobs.iter().map(|(d, _)| *d).collect();
    ZeroBlobs {
        manifest: manifest.to_canonical_bytes().unwrap(),
        sizes: blobs.iter().map(|(d, size)| (blob_filename(d).to_string(), *size)).collect(),
        read: std::rc::Rc::default(),
    }
}

/// The blobs of a package are bounded together, not only one by one, and the reading stops there.
#[test]
fn the_blobs_of_a_package_are_bounded_together() {
    let source = zero_blobs(&[100_000, 200_000, 300_000]);
    let upto = |bytes| LoadLimits { max_package_bytes: bytes, ..LoadLimits::default() };
    assert!(Template::load_with_limits(&source, None, upto(600_000)).is_ok());
    source.read.set(0);
    let e = Template::load_with_limits(&source, None, upto(599_999)).unwrap_err();
    assert!(e.is_input_limit() && e.code() == "validation", "{e}");
    assert!(source.read.get() <= 600_000);
    let summary = Template::probe_summary_with_limits(&source, upto(150_000)).unwrap();
    assert_eq!((summary.status, summary.id.is_some()), (TemplateStatus::Invalid, true));
    assert!(summary.error.unwrap().as_untrusted_str().contains("byte limit"));
    assert_eq!(LoadLimits::default().max_package_bytes, MAX_PACKAGE_BYTES);
}

/// A check that is stopped in the middle of a blob reads no more than one further buffer, and gives
/// no verdict on the package.
#[test]
fn a_check_stops_in_the_middle_of_a_blob() {
    let source = zero_blobs(&[10_000_000]);
    let stop_at = 1_000_000;
    let read = std::rc::Rc::clone(&source.read);
    let stopped = Template::probe_summary_until(&source, LoadLimits::default(), &|| read.get() >= stop_at);
    assert_eq!(stopped, Err(TemplateError::Cancelled));
    assert!(source.read.get() < stop_at + STREAM_BUF_BYTES as u64, "{}", source.read.get());
    let whole = Template::probe_summary_until(&source, LoadLimits::default(), &|| false).unwrap().unwrap();
    assert_eq!(whole.status, TemplateStatus::Valid);
}
