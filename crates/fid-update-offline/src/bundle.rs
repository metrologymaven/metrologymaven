//! The check of an update bundle (spec node `PLAT.DEPLOY.UPDATE.VERIFY`).
//!
//! A bundle is a folder with [`ENVELOPE_FILE`] and the files its payload, the update manifest, lists.
//! The payload (canonical JSON, schema 1) is an object with `schema_version`, `version`, `channel`,
//! `os`, `arch`, `from_versions` (a SemVer range), `files: [{relpath, sha256, size}]` in byte order
//! of `relpath`, and optionally `key_transitions` (DSSE envelopes, `PLAT.DEPLOY.UPDATE.KEYROT`) with
//! the public keys they name in `new_keys` (PEM).
//!
//! [`verify`] opens nothing but the envelope until its signature holds. Then it checks the payload,
//! the platform, the versions and every file, in that order, and names the first thing that is
//! wrong. The transitions and new keys have to be read before the signature is known to be good;
//! they are bounded, and by themselves they give no trust (see [`crate::keys`]).

use crate::keys::{KeySet, TrustedKey};
use crate::{text, Obj};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_install::install_manifest::{check_path_list, hash_file, walk};
use fid_platform_core::matrix::{Arch, OsFamily};
use fid_sign_core::{Envelope, Fingerprint, PublicKey};
use fid_types::Digest;
use semver::{Comparator, Op, Version, VersionReq};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

/// The signed update manifest at the root of a bundle.
pub const ENVELOPE_FILE: &str = "update-manifest.dsse.json";
/// DSSE payload type of an update manifest.
pub const UPDATE_PAYLOAD_TYPE: &str = "application/vnd.fid.update-bundle+json";
/// Largest envelope and payload read.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
/// Most files in a bundle.
pub const MAX_FILES: usize = 200_000;
const MAX_DEPTH: usize = 8;
const REQUIRED: [&str; 7] = ["arch", "channel", "files", "from_versions", "os", "schema_version", "version"];
const OPTIONAL: [&str; 2] = ["key_transitions", "new_keys"];

/// One file of a bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateFile {
    pub relpath: String,
    pub sha256: Digest,
    pub size: u64,
}

/// The update manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateManifest {
    pub version: Version,
    pub channel: String,
    pub os: OsFamily,
    pub arch: Arch,
    pub from_versions: VersionReq,
    pub files: Vec<UpdateFile>,
}

/// What is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: Version,
    pub os: OsFamily,
    pub arch: Arch,
}

/// A bundle that passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedBundle {
    pub manifest: UpdateManifest,
    /// The bundle folder.
    pub root: PathBuf,
    /// SHA-256 of the signed payload.
    pub manifest_digest: Digest,
    /// The key that signed it.
    pub signer: Fingerprint,
}

/// Why a file of the bundle does not match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileReason {
    Missing,
    Size,
    Digest,
    Unlisted,
    Unreadable,
}

impl FileReason {
    pub fn as_str(self) -> &'static str {
        match self {
            FileReason::Missing => "missing",
            FileReason::Size => "size",
            FileReason::Digest => "digest",
            FileReason::Unlisted => "unlisted",
            FileReason::Unreadable => "unreadable",
        }
    }
}

/// Why a bundle is refused: the first check that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// There is no envelope.
    SignatureMissing,
    /// The envelope cannot be read, or no key trusted for its version signed it.
    SignatureInvalid,
    /// The envelope signs something that is no update manifest.
    WrongPayloadType,
    /// The signed payload is not a valid update manifest.
    Malformed { detail: String },
    /// The bundle is for another operating system or architecture.
    WrongPlatform,
    /// The installed version is outside `from_versions`.
    NotUpgradableFrom,
    /// The bundle is older than what is installed.
    Downgrade,
    /// The bundle is what is installed.
    SameVersion,
    /// The first file, in byte order, that does not match.
    FileMismatch { relpath: String, reason: FileReason },
}

impl Refusal {
    /// The stable name of the check.
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::SignatureMissing => "SignatureMissing",
            Refusal::SignatureInvalid => "SignatureInvalid",
            Refusal::WrongPayloadType => "WrongPayloadType",
            Refusal::Malformed { .. } => "Malformed",
            Refusal::WrongPlatform => "WrongPlatform",
            Refusal::NotUpgradableFrom => "NotUpgradableFrom",
            Refusal::Downgrade => "Downgrade",
            Refusal::SameVersion => "SameVersion",
            Refusal::FileMismatch { .. } => "FileMismatch",
        }
    }

    /// `{status: "refused", refusal: {check, ...}}`.
    pub fn to_cvalue(&self) -> CValue {
        let mut why = vec![("check", CValue::Str(self.code().into()))];
        match self {
            Refusal::Malformed { detail } => why.push(("detail", CValue::Str(detail.clone()))),
            Refusal::FileMismatch { relpath, reason } => {
                why.push(("reason", CValue::Str(reason.as_str().into())));
                why.push(("relpath", CValue::Str(relpath.clone())));
            }
            _ => {}
        }
        object(vec![("refusal", object(why)), ("status", CValue::Str("refused".into()))])
    }
}

impl VerifiedBundle {
    /// `{status: "verified", version, files, manifest_digest, signer}`.
    pub fn to_cvalue(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_string());
        object(vec![
            ("files", CValue::Num(self.manifest.files.len() as f64)),
            ("manifest_digest", text(self.manifest_digest.as_str())),
            ("signer", text(self.signer.as_str())),
            ("status", text("verified")),
            ("version", text(&self.manifest.version.to_string())),
        ])
    }
}

fn object(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// How [`verify_with`] looks at a bundle. Tests record what is opened, and when.
pub trait BundleFiles {
    /// The bytes of [`ENVELOPE_FILE`], at most one more than [`MAX_BYTES`].
    fn envelope(&self) -> std::io::Result<Vec<u8>>;
    /// Every file of the bundle by relative path, or the path that could not be read.
    fn list(&self) -> Result<Vec<String>, String>;
    /// Digest and size of a file; `None` if it cannot be read as a regular file.
    fn hash(&self, relpath: &str) -> Option<(Digest, u64)>;
}

/// A bundle folder on disk. Symbolic links are never followed.
#[derive(Debug, Clone)]
pub struct Folder(pub PathBuf);

impl BundleFiles for Folder {
    fn envelope(&self) -> std::io::Result<Vec<u8>> {
        let path = self.0.join(ENVELOPE_FILE);
        if !std::fs::symlink_metadata(&path)?.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut out = Vec::new();
        std::fs::File::open(&path)?.take(MAX_BYTES as u64 + 1).read_to_end(&mut out)?;
        Ok(out)
    }

    fn list(&self) -> Result<Vec<String>, String> {
        match walk(&self.0) {
            Ok(files) => Ok(files.into_iter().map(|(rel, _)| rel).collect()),
            Err(errors) => Err(errors.first().map_or_else(String::new, |e| e.path().unwrap_or(".").to_string())),
        }
    }

    fn hash(&self, relpath: &str) -> Option<(Digest, u64)> {
        hash_file(&self.0.join(relpath), relpath).ok()
    }
}

/// Checks the bundle in `dir` for `installed`, trusting `trusted` and the keys that its transition
/// statements lead to.
pub fn verify(
    dir: &Path,
    trusted: &KeySet,
    installed: &Installed,
    allow_downgrade: bool,
) -> Result<VerifiedBundle, Refusal> {
    verify_with(&Folder(dir.to_path_buf()), dir, trusted, installed, allow_downgrade)
}

/// [`verify`] over given files; `root` is what [`VerifiedBundle::root`] states.
pub fn verify_with(
    files: &dyn BundleFiles,
    root: &Path,
    trusted: &KeySet,
    installed: &Installed,
    allow_downgrade: bool,
) -> Result<VerifiedBundle, Refusal> {
    let bytes = files.envelope().map_err(|e| match e.kind() {
        ErrorKind::NotFound => Refusal::SignatureMissing,
        _ => Refusal::SignatureInvalid,
    })?;
    if bytes.len() > MAX_BYTES {
        return Err(malformed("the envelope is larger than 32 MiB"));
    }
    let envelope = Envelope::from_json(&bytes).map_err(|_| Refusal::SignatureInvalid)?;
    if envelope.payload_type != UPDATE_PAYLOAD_TYPE {
        return Err(Refusal::WrongPayloadType);
    }
    let payload = match parse_with_limits(&envelope.payload, MAX_BYTES, MAX_DEPTH) {
        Ok(CValue::Obj(o)) => Ok(o),
        Ok(_) => Err(malformed("the manifest is not an object")),
        Err(e) => Err(malformed(e.code())),
    };
    // A payload that cannot be read has no transitions; whether it was signed at all is said first.
    let trusted = match &payload {
        Ok(o) => with_transitions(trusted, o)?,
        Err(_) => trusted.clone(),
    };
    let mut signers = trusted.keys().values().filter(|k| fid_sign_core::verify(&envelope, &k.key).is_ok()).peekable();
    signers.peek().ok_or(Refusal::SignatureInvalid)?;

    let manifest = parse_manifest(&payload?)?;
    // A key that replaced another signs from its first version on, nothing older. Of several
    // signatures one that may sign this version is enough.
    let may =
        |k: &&TrustedKey| k.from_version.as_ref().is_none_or(|v| manifest.version.cmp_precedence(v) != Ordering::Less);
    let signer = signers.find(may).ok_or(Refusal::SignatureInvalid)?;
    if (manifest.os, manifest.arch) != (installed.os, installed.arch) {
        return Err(Refusal::WrongPlatform);
    }
    match manifest.version.cmp_precedence(&installed.version) {
        Ordering::Equal => return Err(Refusal::SameVersion),
        Ordering::Less if !allow_downgrade => return Err(Refusal::Downgrade),
        // `from_versions` says what the bundle upgrades; a permitted downgrade starts above it.
        Ordering::Less => {}
        Ordering::Greater if !in_range(&manifest.from_versions, &installed.version) => {
            return Err(Refusal::NotUpgradableFrom);
        }
        Ordering::Greater => {}
    }
    check_files(files, &manifest.files)?;
    Ok(VerifiedBundle {
        root: root.to_path_buf(),
        manifest_digest: Digest::from_bytes(digest_bytes(&envelope.payload).0),
        signer: signer.key.fingerprint(),
        manifest,
    })
}

/// Whether `range` takes `version` in. Cargo's rule leaves pre-releases out of a range that names none,
/// which would strand users of a beta: here `1.2.0-beta.1` counts as `1.2.0`, but is still below a
/// range that begins at `1.2.0`.
fn in_range(range: &VersionReq, version: &Version) -> bool {
    if version.pre.is_empty() || range.matches(version) {
        return range.matches(version);
    }
    let same = |c: &Comparator| {
        (c.major, c.minor.unwrap_or(0), c.patch.unwrap_or(0)) == (version.major, version.minor, version.patch)
    };
    let begins_here = |c: &Comparator| same(c) && !matches!(c.op, Op::Less | Op::LessEq | Op::Greater);
    let decided = range.comparators.iter().any(|c| begins_here(c) || (same(c) && !c.pre.is_empty()));
    !decided && range.matches(&Version::new(version.major, version.minor, version.patch))
}

fn malformed(detail: &str) -> Refusal {
    Refusal::Malformed { detail: detail.to_string() }
}

fn with_transitions(trusted: &KeySet, payload: &Obj) -> Result<KeySet, Refusal> {
    let list = |key: &str| match payload.get(key) {
        None => Ok(&[][..]),
        Some(CValue::Arr(a)) if a.len() <= crate::keys::MAX_TRANSITIONS => Ok(a.as_slice()),
        Some(_) => Err(malformed(&format!("`{key}` must be a list of at most 64"))),
    };
    let statements: Vec<Vec<u8>> = list("key_transitions")?.iter().filter_map(|v| to_canonical_bytes(v).ok()).collect();
    let pem = |v: &CValue| match v {
        CValue::Str(s) => PublicKey::from_pem(s).ok(),
        _ => None,
    };
    let candidates: Vec<PublicKey> = list("new_keys")?.iter().filter_map(pem).collect();
    let (set, _) = trusted.extend(&statements, &candidates).map_err(|e| malformed(&e.to_string()))?;
    Ok(set)
}

fn parse_manifest(o: &Obj) -> Result<UpdateManifest, Refusal> {
    let bad = |key: &str| malformed(&format!("bad `{key}`"));
    if let Some(key) = REQUIRED.iter().find(|k| !o.contains_key(**k)) {
        return Err(bad(key));
    }
    if o.keys().any(|k| !REQUIRED.contains(&k.as_str()) && !OPTIONAL.contains(&k.as_str())) {
        return Err(malformed("unknown field"));
    }
    if o.get("schema_version") != Some(&CValue::Num(1.0)) {
        return Err(bad("schema_version"));
    }
    let field = |key: &str| text(o, key, 256).ok_or_else(|| bad(key));
    let channel = field("channel")?.to_string();
    if !["nightly", "beta", "stable", "lts"].contains(&channel.as_str()) {
        return Err(bad("channel"));
    }
    let rows = match o.get("files") {
        Some(CValue::Arr(rows)) if !rows.is_empty() && rows.len() <= MAX_FILES => rows,
        _ => return Err(bad("files")),
    };
    let file = |v: &CValue| -> Option<UpdateFile> {
        let CValue::Obj(f) = v else { return None };
        let size = match f.get("size") {
            Some(CValue::Num(n)) if n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(n) => *n as u64,
            _ => return None,
        };
        let sha256 = Digest::parse(text(f, "sha256", 71)?).ok()?;
        (f.len() == 3).then_some(())?;
        Some(UpdateFile { relpath: text(f, "relpath", 1024)?.to_string(), sha256, size })
    };
    let files: Vec<UpdateFile> = rows.iter().map(file).collect::<Option<_>>().ok_or_else(|| bad("files"))?;
    check_path_list(files.iter().map(|f| f.relpath.as_str())).map_err(|e| malformed(&e.to_string()))?;
    if files.iter().any(|f| f.relpath == ENVELOPE_FILE) {
        return Err(bad("files"));
    }
    Ok(UpdateManifest {
        version: Version::parse(field("version")?).map_err(|_| bad("version"))?,
        channel,
        os: OsFamily::from_name(field("os")?).ok_or_else(|| bad("os"))?,
        arch: Arch::from_name(field("arch")?).ok_or_else(|| bad("arch"))?,
        from_versions: VersionReq::parse(field("from_versions")?).map_err(|_| bad("from_versions"))?,
        files,
    })
}

/// REQ-003: listed and present files must be the same, byte for byte; the first difference in byte
/// order of the paths is the one reported.
fn check_files(files: &dyn BundleFiles, listed: &[UpdateFile]) -> Result<(), Refusal> {
    let refuse = |relpath: &str, reason| Err(Refusal::FileMismatch { relpath: relpath.to_string(), reason });
    let present: BTreeSet<String> = match files.list() {
        Ok(p) => p.into_iter().filter(|p| p != ENVELOPE_FILE).collect(),
        Err(path) => return refuse(&path, FileReason::Unreadable),
    };
    let listed: BTreeMap<&str, &UpdateFile> = listed.iter().map(|f| (f.relpath.as_str(), f)).collect();
    let all: BTreeSet<&str> = listed.keys().copied().chain(present.iter().map(String::as_str)).collect();
    for path in all {
        match listed.get(path) {
            None => return refuse(path, FileReason::Unlisted),
            Some(_) if !present.contains(path) => return refuse(path, FileReason::Missing),
            Some(want) => match files.hash(path) {
                None => return refuse(path, FileReason::Unreadable),
                Some((_, size)) if size != want.size => return refuse(path, FileReason::Size),
                Some((digest, _)) if digest != want.sha256 => return refuse(path, FileReason::Digest),
                Some(_) => {}
            },
        }
    }
    Ok(())
}
