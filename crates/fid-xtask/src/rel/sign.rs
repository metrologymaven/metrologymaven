//! `cargo xtask rel sign`: signs the statements of a release after a person approved it (spec node
//! `ECO.REL.SIGN.CUSTODY`).
//!
//! **Nothing that is signed is taken as given.** `rel sign` reads no finished statement. It makes each one
//! from what a person approved and from the files as the systems signed them. `--inputs` has:
//!
//! - `presign/`: what the person approved, all of it. [`presign_digest`] over it has to be the one in
//!   `approval.json` (`rel presign-digest` prints it). It has every unsigned artefact and SBOM,
//!   `release-gates.json`, and the drafts `release-manifest.json`, `evidence-statement.json` and
//!   `feed.json`: the statements as they would be if no system signed anything. For an LTS feed with other
//!   lines, also the signed feed before this one, `previous-feed.dsse.json`.
//! - `signed/`: the files that the systems signed, and their SBOMs. Only files that [`changes_when_signed`]
//!   allows by the `os` of the approved draft.
//!   Each is compared with the approved one: nothing but signatures, and what follows from them, may differ
//!   ([`crate::rel::same`]). A `.dmg` or `.pkg` cannot be compared and is refused.
//! - `os-readiness.json`: that the tools of the systems found the signature of each of these files good, by
//!   its digest.
//!
//! Where each signed field comes from ([`SOURCES`] has the same as a table, which a test goes through):
//!
//! - the digest and the size of a file in `signed/`: from the file itself;
//! - everything else: from the approved draft, unchanged;
//! - `SHA256SUMS` and its statement: names from the draft, digests and sizes as above;
//! - the signing record: from the approval, the key and the digests above.
//!
//! The drafts have to agree with each other, with the approved files and with the tag. An SBOM in `signed/`
//! may differ from the approved one in the digests of signed files only.
//!
//! `rel sign-check` does all of this without a key and writes the statements and `signing-record.json`, so
//! that a person can read what the systems changed before anything is signed or published.
//!
//! Each statement becomes a DSSE envelope; `SHA256SUMS` gets an OpenSSH signature that `ssh-keygen -Y
//! verify -n fid-release` accepts. Ed25519 only, so the same key and inputs give the same bytes (D0).
//! Update bundles and key transitions, which `fid-update-offline` reads, are not signed by this tool.
//!
//! **Keys.** What a key may sign is what `KEYS.md` says of its fingerprint, not what the caller says: a
//! release key signs beta, stable and lts and nothing without an approval; a nightly key signs nightly, for
//! which nobody is asked (`release/RUNBOOK.md`), and nothing else. A key is read from an environment
//! variable, after every other check has passed, and is neither written nor printed.
//! A hardware token (`--pkcs11`) is not supported yet and is refused.
//!
//! **Approvals.** One is good for the run it was given in, and not from the person who started that run.

use crate::qual::input;
use crate::rel::keys::{self, KeyRow};
use crate::rel::same;
use crate::rel::sbom::is_valid_time;
use crate::rel::sums::{hash_file, is_valid_name, unsummed_kind, KIND_SBOM};
use crate::rel::version::{parse_tag, parse_version, Channel, Version};
use ed25519_dalek::{Signer as _, SigningKey};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_sign_core::{sign_envelope, Alg, Envelope, PublicKey, SignError};
use sha2::{Digest as _, Sha512};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use zeroize::Zeroizing;

/// Namespace of the signature over `SHA256SUMS`.
pub const SSH_NAMESPACE: &str = "fid-release";
const SUMS: &str = "SHA256SUMS";
const GATES: &str = "release-gates.json";
const MANIFEST: &str = "release-manifest.json";
const EVIDENCE: &str = "evidence-statement.json";
const FEED: &str = "feed.json";
const PREVIOUS_FEED: &str = "previous-feed.dsse.json";
const RECORD: &str = "signing-record.json";
const SUMS_STATEMENT: &str = "sums-statement.json";
const READINESS: &str = "os-readiness.json";
/// The files of `presign/` that are not files of the release.
const CONTROL: [&str; 5] = [GATES, MANIFEST, EVIDENCE, FEED, PREVIOUS_FEED];
const FEED_TYPE: &str = "application/vnd.fid.channel-feed+json";

/// Where the approval of each field comes from: document, field (`*` for any entry or name), source. [`prepare`]
/// makes every statement from these sources only; a test goes through every field of every signed document
/// and fails at one that is not here or has its value from somewhere else.
pub const SOURCES: [(&str, &str, Source); 10] = [
    (MANIFEST, "artefacts.*.sha256", Source::File),
    (MANIFEST, "artefacts.*.size", Source::File),
    (MANIFEST, "**", Source::Draft),
    (EVIDENCE, "**", Source::Draft),
    ("feeds/*.json", "**", Source::Draft),
    (SUMS_STATEMENT, "artefacts.*.name", Source::Draft),
    (SUMS_STATEMENT, "artefacts.*.*", Source::File),
    (SUMS_STATEMENT, "artefacts", Source::Draft),
    (SUMS_STATEMENT, "release", Source::Draft),
    (RECORD, "**", Source::Approval),
];

/// See [`SOURCES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The approved draft. Where it has the digest or size of a file that a system signed, that of the
    /// signed file.
    Draft,
    /// The bytes of the file: the approved one, or the signed one.
    File,
    /// `approval.json`, the key, and the digests of the files.
    Approval,
}

pub const USAGE: &str = "usage: cargo xtask rel sign --approval <approval.json> --run-id <id> --inputs <dir> \
     (--key-env <VAR> | --pkcs11 <uri>) [--key-class release] [--keys <dir of KEYS.md>] --out <dir>\n       \
     cargo xtask rel sign --inputs <dir> (--key-env <VAR> | --pkcs11 <uri>) --key-class nightly \
     [--keys <dir of KEYS.md>] --out <dir>\n       \
     cargo xtask rel sign-check [--approval <approval.json> --run-id <id>] --inputs <dir> \
     [--key-class release|nightly] [--keys <dir of KEYS.md>] --out <dir>\n       \
     cargo xtask rel presign-digest --inputs <dir>";

type Obj = BTreeMap<String, CValue>;

/// Why nothing was signed. [`fmt::Display`] gives the line the tool prints; none holds key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignFail {
    /// There is no approval, or it is not a complete one.
    NoApproval(String),
    /// The one who started the release approved it.
    SelfApproval(String),
    /// The files are not those that were approved.
    DigestMismatch {
        approved: String,
        found: String,
    },
    /// The key is not for a payload of this channel.
    KeyClass(String),
    KeyUnavailable(String),
    /// The signature of a system is not shown to be good.
    OsSignature(String),
    /// The gates do not say `pass`.
    Gates(String),
    /// A statement is of another release, or two of them disagree.
    Release(String),
    /// An input cannot be read, or the output cannot be written. Exit 2.
    Input(String),
}

impl fmt::Display for SignFail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignFail::NoApproval(why) => write!(f, "SIGN-NO-APPROVAL {why}"),
            SignFail::SelfApproval(who) => write!(f, "SIGN-SELF-APPROVAL {who} started this release and approved it"),
            SignFail::DigestMismatch { approved, found } => {
                write!(f, "SIGN-DIGEST-MISMATCH approved {approved}, found {found}")
            }
            SignFail::KeyClass(why) => write!(f, "SIGN-KEY-CLASS {why}"),
            SignFail::KeyUnavailable(why) => write!(f, "SIGN-KEY-UNAVAILABLE {why}"),
            SignFail::OsSignature(why) => write!(f, "SIGN-OS-SIGNATURE {why}"),
            SignFail::Gates(why) => write!(f, "SIGN-GATES {why}"),
            SignFail::Release(why) => write!(f, "SIGN-RELEASE-MISMATCH {why}"),
            SignFail::Input(why) => write!(f, "SIGN-INPUT {why}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyClass {
    Release,
    Nightly,
}

impl KeyClass {
    fn name(self) -> &'static str {
        match self {
            KeyClass::Release => "release",
            KeyClass::Nightly => "nightly",
        }
    }
}

// ------------------------------------------------------------------ inputs

fn object(path: &Path) -> Result<Obj, SignFail> {
    object_in(&path.display().to_string(), &input::read(path).map_err(SignFail::Input)?)
}

fn object_in(what: &str, bytes: &[u8]) -> Result<Obj, SignFail> {
    match parse_with_limits(bytes, input::MAX_INPUT_BYTES, 32) {
        Ok(CValue::Obj(o)) => Ok(o),
        Ok(_) => Err(SignFail::Input(format!("{what}: not an object"))),
        Err(e) => Err(SignFail::Input(format!("{what}: {}", e.code()))),
    }
}

fn text<'a>(o: &'a Obj, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) if !s.trim().is_empty() && !s.chars().any(char::is_control) => Some(s),
        _ => None,
    }
}

/// The names in a folder that may hold only regular files with plain names, sorted.
fn names(dir: &Path) -> Result<Vec<String>, SignFail> {
    let io = |e: std::io::Error| SignFail::Input(format!("{}: {e}", dir.display()));
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_valid_name(&name) || !entry.file_type().map_err(io)?.is_file() {
            return Err(SignFail::Input(format!("{}: {name:?} is not a file with a plain name", dir.display())));
        }
        out.push(name);
    }
    out.sort();
    Ok(out)
}

/// The digest a person approves (`ECO.REL.PROC.FLOW`): SHA-256 over the canonical JSON list of
/// `{"name", "sha256"}` of every file in `dir`, sorted by name.
pub fn presign_digest(dir: &Path) -> Result<String, SignFail> {
    digest_of(&digests(dir)?)
}

fn digests(dir: &Path) -> Result<Digests, SignFail> {
    let mut out = Digests::new();
    for name in names(dir)? {
        let path = dir.join(&name);
        let measured = if name.ends_with(".json") {
            let bytes = input::read(&path).map_err(SignFail::Input)?;
            Measured { digest: digest_bytes(&bytes).to_string(), size: bytes.len() as u64, json: Some(bytes) }
        } else {
            let (digest, size) = hash_file(&path).map_err(|e| SignFail::Input(format!("{name}: {e}")))?;
            Measured { digest: digest.to_string(), size, json: None }
        };
        out.insert(name, measured);
    }
    Ok(out)
}

fn digest_of(files: &Digests) -> Result<String, SignFail> {
    if files.is_empty() {
        return Err(SignFail::Input("presign: no files".into()));
    }
    let row = |(name, file): (&String, &Measured)| strings(&[("name", name), ("sha256", &file.digest)]);
    let bytes = to_canonical_bytes(&CValue::Arr(files.iter().map(row).collect()));
    Ok(digest_bytes(&bytes.map_err(|e| SignFail::Input(e.to_string()))?).to_string())
}

fn strings(rows: &[(&str, &str)]) -> CValue {
    CValue::Obj(rows.iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect())
}

/// The files in a folder by name.
type Digests = BTreeMap<String, Measured>;

/// A file as it was read, once.
struct Measured {
    /// `sha256:` form.
    digest: String,
    size: u64,
    /// The bytes that the digest is of, for `.json` files, so that nothing is read again.
    json: Option<Vec<u8>>,
}

/// The document `name` among the files of a folder.
fn document(files: &Digests, name: &str) -> Result<Obj, SignFail> {
    let bytes = files.get(name).and_then(|f| f.json.as_deref());
    object_in(name, bytes.ok_or_else(|| SignFail::Input(format!("{name} is not there")))?)
}

/// What a person approved.
struct Approval {
    version: Version,
    channel: Channel,
    presign_digest: String,
    run_id: String,
    approver: String,
}

/// Reads `approval` and compares it with the run and with `presign`.
fn approved(approval: Option<&Path>, run_id: Option<&str>, files: &Digests) -> Result<Approval, SignFail> {
    let no = |why: &str| SignFail::NoApproval(why.to_string());
    let path = approval.ok_or_else(|| no("no approval.json was given"))?;
    if !path.is_file() {
        return Err(no("approval.json is not there"));
    }
    let o = object(path)?;
    let need = |key: &str| text(&o, key).ok_or_else(|| no(&format!("it has no `{key}`")));
    let (tag, want, approver) = (need("tag")?, need("presign_digest")?, need("approver")?);
    if approver.ends_with("[bot]") {
        return Err(no("the approver is a bot"));
    }
    let started_by = o.get("started_by").map(texts).unwrap_or_default();
    if started_by.is_empty() {
        return Err(no("it does not say who started the run"));
    }
    if started_by.iter().any(|s| s.eq_ignore_ascii_case(approver)) {
        return Err(SignFail::SelfApproval(format!("{approver:?}")));
    }
    if !is_valid_time(need("approved_at")?) {
        return Err(no("`approved_at` is not YYYY-MM-DDThh:mm:ssZ"));
    }
    let of = need("run_id")?;
    if Some(of) != run_id {
        return Err(no(&format!("it was given in run {of}, not in this one")));
    }
    let version = parse_tag(tag).map_err(|e| no(&e.to_string()))?;

    let found = digest_of(files)?;
    if found != want {
        return Err(SignFail::DigestMismatch { approved: want.to_string(), found });
    }
    let gates = document(files, GATES)?;
    if text(&gates, "release") != Some(tag) {
        return Err(SignFail::Gates(format!("{GATES} is not of {tag}")));
    }
    if text(&gates, "verdict") != Some("pass") {
        return Err(SignFail::Gates(format!("the verdict on {tag} is not `pass`")));
    }
    let channel = text(&gates, "channel").and_then(Channel::parse);
    let channel = channel.ok_or_else(|| SignFail::Gates(format!("{GATES} names no channel")))?;
    if !channel.allows(&version) {
        return Err(SignFail::Gates(format!("{tag} is no version of the channel {}", channel.name())));
    }
    Ok(Approval { version, channel, presign_digest: found, run_id: of.to_string(), approver: approver.to_string() })
}

/// The texts of a list; empty when it is not one.
fn texts(v: &CValue) -> Vec<String> {
    let CValue::Arr(rows) = v else { return Vec::new() };
    let all: Option<Vec<String>> =
        rows.iter().map(|r| if let CValue::Str(s) = r { Some(s.clone()) } else { None }).collect();
    all.unwrap_or_default().into_iter().filter(|s| !s.trim().is_empty()).collect()
}

fn list<'a>(o: &'a Obj, key: &str, what: &str) -> Result<&'a [CValue], SignFail> {
    match o.get(key) {
        Some(CValue::Arr(rows)) => Ok(rows),
        _ => Err(SignFail::Input(format!("{what}: `{key}` is not a list"))),
    }
}

/// Whether the signature of a system goes into the file: Windows programs and installers, everything of
/// macOS, and `.rpm`.
pub fn changes_when_signed(name: &str, os: &str) -> bool {
    matches!(os, "windows" | "macos") || name.ends_with(".rpm")
}

/// A file that is not the approved one byte for byte, because a system signed it.
struct Changed {
    name: String,
    /// Without `sha256:`.
    before: String,
    after: String,
    size: u64,
}

fn hex(digest: &str) -> &str {
    digest.strip_prefix("sha256:").unwrap_or(digest)
}

/// `draft` with the digests and sizes of the signed files in place of those of the approved ones. An object
/// is about a file when it has its digest under `sha256` or `checksumValue`, and its `name` if it has one of
/// a file.
fn finished(draft: &CValue, changed: &[Changed], files: &BTreeMap<String, String>) -> CValue {
    match draft {
        CValue::Arr(rows) => CValue::Arr(rows.iter().map(|r| finished(r, changed, files)).collect()),
        CValue::Obj(o) => {
            let mut out: Obj = o.iter().map(|(k, v)| (k.clone(), finished(v, changed, files))).collect();
            // Another file of the release may have the same bytes.
            let named = |c: &Changed| text(o, "name").is_none_or(|n| n == c.name || !files.contains_key(n));
            for key in ["sha256", "checksumValue"] {
                let Some(old) = text(o, key) else { continue };
                let Some(c) = changed.iter().find(|c| hex(old) == c.before && named(c)) else { continue };
                out.insert(key.into(), CValue::Str(old.replace(&c.before, &c.after)));
                match o.get("size") {
                    Some(CValue::Num(_)) => out.insert("size".into(), CValue::Num(c.size as f64)),
                    Some(CValue::Str(_)) => out.insert("size".into(), CValue::Str(c.size.to_string())),
                    _ => None,
                };
            }
            CValue::Obj(out)
        }
        other => other.clone(),
    }
}

/// The files of the draft manifest: name to operating system. They are the approved ones, no more and no
/// fewer, with their digests and sizes.
fn release_files(manifest: &Obj, approved: &Digests) -> Result<BTreeMap<String, String>, SignFail> {
    let mut out = BTreeMap::new();
    for row in list(manifest, "artefacts", MANIFEST)? {
        let CValue::Obj(o) = row else { return Err(SignFail::Input(format!("{MANIFEST}: a file is not an object"))) };
        let (Some(name), Some(sha256)) = (text(o, "name"), text(o, "sha256")) else {
            return Err(SignFail::Input(format!("{MANIFEST}: a file without a name or a digest")));
        };
        let file = approved.get(name).filter(|_| !CONTROL.contains(&name));
        let Measured { digest, size, .. } = file.ok_or_else(|| SignFail::Release(format!("nobody approved {name}")))?;
        if hex(digest) != sha256 || o.get("size") != Some(&CValue::Num(*size as f64)) {
            return Err(SignFail::Release(format!("{MANIFEST} and the approved {name} differ")));
        }
        if out.insert(name.to_string(), text(o, "os").unwrap_or("").to_string()).is_some() {
            return Err(SignFail::Input(format!("{MANIFEST}: {name} is there twice")));
        }
    }
    match approved.keys().find(|n| !CONTROL.contains(&n.as_str()) && !out.contains_key(*n)) {
        Some(name) => Err(SignFail::Release(format!("{name} was approved and is not in the release"))),
        None => Ok(out),
    }
}

/// The files in `signed/`, each allowed to be there and shown to be good.
fn signed_files(
    inputs: &Path,
    files: &BTreeMap<String, String>,
    approved: &Digests,
    channel: Channel,
) -> Result<Vec<Changed>, SignFail> {
    let dir = inputs.join("signed");
    let signed = if dir.exists() { digests(&dir)? } else { Digests::new() };
    let of_sbom = |name: &str| name.strip_suffix(".spdx.json").map(str::to_string);
    let may_change = |name: &str| files.get(name).is_some_and(|os| changes_when_signed(name, os));
    let mut changed = Vec::new();
    for (name, Measured { digest, size, .. }) in &signed {
        if !files.contains_key(name) || !may_change(&of_sbom(name).unwrap_or_else(|| name.clone())) {
            return Err(SignFail::Release(format!(
                "signed/{name}: no system signs a file of that name in this release"
            )));
        }
        let before = approved.get(name).map(|f| hex(&f.digest).to_string()).unwrap_or_default();
        changed.push(Changed { name: name.clone(), before, after: hex(digest).to_string(), size: *size });
    }
    // Before a release, everything that a system has to sign is signed, and so is its SBOM.
    if channel != Channel::Nightly {
        let sbom = |n: &String| of_sbom(n).is_some_and(|of| may_change(&of));
        if let Some(name) = files.keys().find(|n| (may_change(n) || sbom(n)) && !signed.contains_key(*n)) {
            return Err(SignFail::OsSignature(format!("{name} is not in signed/")));
        }
    }
    readiness(inputs, &changed, channel)?;
    // Compared with the approved file, only what a signature changes may be another.
    for c in changed.iter().filter(|c| of_sbom(&c.name).is_none() && c.before != c.after) {
        let read = |at: &Path| std::fs::read(at).map_err(|e| SignFail::Input(format!("{}: {e}", at.display())));
        let (before, after) = (read(&inputs.join("presign").join(&c.name))?, read(&dir.join(&c.name))?);
        same::compare(&c.name, &before, &after).map_err(|e| SignFail::Release(format!("signed/{}: {e}", c.name)))?;
        // What was compared is what was measured.
        if hex(&digest_bytes(&before).to_string()) != c.before || hex(&digest_bytes(&after).to_string()) != c.after {
            return Err(SignFail::Input(format!("signed/{} changed while it was read", c.name)));
        }
    }
    for c in changed.iter().filter(|c| of_sbom(&c.name).is_some()) {
        let draft = document(approved, &c.name)?;
        let now = document(&signed, &c.name)?;
        if finished(&CValue::Obj(draft), &changed, files) != CValue::Obj(now) {
            return Err(SignFail::Release(format!(
                "signed/{}: more than the digests of signed files differs from the approved one",
                c.name
            )));
        }
    }
    Ok(changed)
}

/// `os-readiness.json` says of every signed file, by its digest, that its signature is verified.
fn readiness(inputs: &Path, changed: &[Changed], channel: Channel) -> Result<(), SignFail> {
    let signed: Vec<&Changed> = changed.iter().filter(|c| !c.name.ends_with(".spdx.json")).collect();
    if signed.is_empty() {
        return Ok(());
    }
    let no = |why: String| SignFail::OsSignature(why);
    let path = inputs.join(READINESS);
    if !path.is_file() {
        return Err(no(format!("{READINESS} is not there")));
    }
    let o = object(&path)?;
    for (key, want) in [("channel", channel.name()), ("mode", "production"), ("verdict", "pass")] {
        if text(&o, key) != Some(want) {
            return Err(no(format!("{READINESS}: `{key}` is not `{want}`")));
        }
    }
    let rows = list(&o, "files", READINESS)?;
    for c in signed {
        let good = |r: &CValue| {
            matches!(r, CValue::Obj(r) if text(r, "name") == Some(&c.name)
                && text(r, "sha256").map(hex) == Some(&c.after)
                && text(r, "signature") == Some("verified"))
        };
        if !rows.iter().any(good) {
            return Err(no(format!("{READINESS} does not say that the signature of {} is verified", c.name)));
        }
    }
    Ok(())
}

/// What the feed says of the release itself has to be what the manifest says.
fn check_latest(latest: Option<&CValue>, manifest: &Obj) -> Result<(), SignFail> {
    let differ = |key: &str| SignFail::Release(format!("{FEED} and {MANIFEST} differ in `{key}`"));
    let Some(CValue::Obj(latest)) = latest else { return Err(SignFail::Input(format!("{FEED}: no latest release"))) };
    for (key, value) in latest {
        if key != "artefacts" && manifest.get(key) != Some(value) {
            return Err(differ(key));
        }
    }
    if latest.get("version").is_none() {
        return Err(differ("version"));
    }
    let known = list(manifest, "artefacts", MANIFEST)?;
    for row in list(latest, "artefacts", FEED)? {
        let CValue::Obj(row) = row else { return Err(differ("artefacts")) };
        // The feed has some of the fields that the manifest has of the same file.
        let same = |k: &CValue| matches!(k, CValue::Obj(k) if row.iter().all(|(key, v)| k.get(key) == Some(v)));
        if ["name", "sha256", "url"].iter().any(|k| text(row, k).is_none()) || !known.iter().any(same) {
            return Err(differ("artefacts"));
        }
    }
    Ok(())
}

/// The LTS feed before this one: its number, and its lines by name. It has to have a good signature of a
/// release key.
fn previous_feed(bytes: &[u8], published: &Published<'_>) -> Result<(f64, BTreeMap<String, CValue>), SignFail> {
    let bad = |why: &str| SignFail::Release(format!("{PREVIOUS_FEED}: {why}"));
    let envelope = Envelope::from_json(bytes).map_err(|e| bad(&e.to_string()))?;
    let good = published.rows.iter().any(|(row, key)| {
        row.class == KeyClass::Release.name()
            && (published.allow_test_keys || !keys::TEST_KEYS.contains(&row.fingerprint.as_str()))
            && key.fingerprint().as_str() == row.fingerprint
            && envelope.payload_type == FEED_TYPE
            && fid_sign_core::verify(&envelope, key).is_ok()
    });
    if !good {
        return Err(bad("no release key of KEYS.md signed it"));
    }
    let feed = match parse_with_limits(&envelope.payload, input::MAX_INPUT_BYTES, 32) {
        Ok(CValue::Obj(feed)) if text(&feed, "channel") == Some(Channel::Lts.name()) => feed,
        _ => return Err(bad("not an LTS feed")),
    };
    let Some(CValue::Num(sequence)) = feed.get("sequence") else { return Err(bad("it has no number")) };
    let mut lines = BTreeMap::new();
    for line in list(&feed, "lines", PREVIOUS_FEED)? {
        let CValue::Obj(o) = line else { continue };
        lines.extend(text(o, "line").map(|name| (name.to_string(), line.clone())));
    }
    Ok((*sequence, lines))
}

/// The draft of the feed of the release's channel. The answer is the lines of the LTS feed before it that it
/// has no more; those are for a person to see, since the end of a line is a decision.
fn check_feed(feed: &Obj, manifest: &Obj, files: &Digests, published: &Published<'_>) -> Result<Vec<String>, SignFail> {
    if text(feed, "channel") != Some(Channel::Lts.name()) {
        return check_latest(feed.get("latest"), manifest).map(|()| Vec::new());
    }
    let (number, before) = match files.get(PREVIOUS_FEED).and_then(|f| f.json.as_deref()) {
        Some(bytes) => previous_feed(bytes, published)?,
        None => (0.0, BTreeMap::new()),
    };
    if !matches!(feed.get("sequence"), Some(CValue::Num(n)) if *n > number) {
        return Err(SignFail::Release(format!(
            "the `sequence` of {FEED} is not above {number}, that of {PREVIOUS_FEED}"
        )));
    }
    let (mut own, mut names) = (0, Vec::new());
    for line in list(feed, "lines", FEED)? {
        let CValue::Obj(o) = line else { return Err(SignFail::Input(format!("{FEED}: a line is not an object"))) };
        let name = text(o, "line").unwrap_or("");
        names.push(name);
        if before.get(name) == Some(line) {
            continue;
        }
        check_latest(o.get("latest"), manifest)?;
        own += 1;
    }
    if own != 1 {
        return Err(SignFail::Release(format!("{FEED} has {own} lines of this release, not one")));
    }
    Ok(before.into_keys().filter(|n| !names.contains(&n.as_str())).collect())
}

/// What is signed: name, payload type, content. Made here, from approved drafts and signed files.
struct Prepared {
    statements: Vec<(String, &'static str, Vec<u8>)>,
    sums: Vec<u8>,
    record: Obj,
}

fn prepare(r: &Request<'_>) -> Result<Prepared, SignFail> {
    let presign = r.inputs.join("presign");
    let approved_files = digests(&presign)?;
    // Nobody is asked for a nightly build; an approval that is given has to be right all the same.
    let approval = match (r.class, r.approval) {
        (KeyClass::Nightly, None) => None,
        _ => Some(approved(r.approval, r.run_id, &approved_files)?),
    };
    let bad = |what: &str, why: &str| SignFail::Input(format!("{what}: {why}"));
    let manifest = document(&approved_files, MANIFEST)?;
    let feed = document(&approved_files, FEED)?;
    // A nightly build has no evidence bundle.
    let evidence = match r.class {
        KeyClass::Nightly if !approved_files.contains_key(EVIDENCE) => None,
        _ => Some(document(&approved_files, EVIDENCE)?),
    };

    // One version, one channel, one key class.
    let version = text(&manifest, "version").ok_or_else(|| bad(MANIFEST, "no version"))?;
    let version = parse_version(version).map_err(|e| bad(MANIFEST, &e.to_string()))?;
    let channel = text(&manifest, "channel").and_then(Channel::parse).ok_or_else(|| bad(MANIFEST, "no channel"))?;
    let class = r.class.name();
    if (channel == Channel::Nightly) != (r.class == KeyClass::Nightly) {
        let what = format!("this is a release on {}; the {class} key does not sign it", channel.name());
        return Err(SignFail::KeyClass(what));
    }
    if !channel.allows(&version) {
        return Err(SignFail::Release(format!("{version} is no version of the channel {}", channel.name())));
    }
    if let Some(a) = &approval {
        if (a.version, a.channel) != (version, channel) {
            let (was, on) = (a.version, a.channel.name());
            let what = format!("{version} on {} is not what was approved, {was} on {on}", channel.name());
            return Err(SignFail::Release(what));
        }
    }
    for (what, o) in [Some((FEED, &feed)), evidence.as_ref().map(|e| (EVIDENCE, e))].into_iter().flatten() {
        if text(o, "channel") != Some(channel.name()) {
            return Err(SignFail::Release(format!("{what} is not of the channel {}", channel.name())));
        }
    }
    if let Some(e) = &evidence {
        let release = text(e, "release").map(|v| v.strip_prefix('v').unwrap_or(v));
        if release != text(&manifest, "version") || e.get("commit") != manifest.get("commit") {
            return Err(SignFail::Release(format!("{EVIDENCE} and {MANIFEST} are of different versions or commits")));
        }
    }
    let of_key = |o: &Obj| text(o, "signing_key") == Some(class);
    let rows = list(&manifest, "artefacts", MANIFEST)?;
    if !of_key(&feed) || !rows.iter().all(|a| matches!(a, CValue::Obj(a) if of_key(a))) {
        return Err(SignFail::KeyClass(format!("the drafts name another key than the {class} key")));
    }
    let dropped = check_feed(&feed, &manifest, &approved_files, &r.published)?;
    let files = release_files(&manifest, &approved_files)?;
    let changed = signed_files(r.inputs, &files, &approved_files, channel)?;

    let canonical = |v: &CValue| to_canonical_bytes(v).map_err(|e| SignFail::Input(e.to_string()));
    let (mut sums, mut summed) = (String::new(), Vec::new());
    for name in files.keys() {
        match unsummed_kind(name) {
            None => {}
            Some(kind) if kind == KIND_SBOM => continue,
            Some(_) => return Err(SignFail::Release(format!("{name} is made by the signing and cannot be approved"))),
        }
        let now = changed.iter().find(|c| c.name == *name).map(|c| (c.after.as_str(), c.size));
        let (sha256, size) =
            now.or_else(|| approved_files.get(name).map(|f| (hex(&f.digest), f.size))).unwrap_or_default();
        sums.push_str(&format!("{sha256}  {name}\n"));
        summed.push(strings(&[("name", name), ("sha256", sha256), ("size", &size.to_string())]));
    }
    let release = CValue::Str(version.to_string());
    let sums_statement = Obj::from([("artefacts".into(), CValue::Arr(summed)), ("release".into(), release)]);
    let mut statements = vec![
        (SUMS_STATEMENT.to_string(), "application/vnd.fid.release-sums+json", canonical(&CValue::Obj(sums_statement))?),
        (
            MANIFEST.to_string(),
            "application/vnd.fid.release-manifest+json",
            canonical(&finished(&CValue::Obj(manifest), &changed, &files))?,
        ),
        (
            format!("feeds/{}.json", channel.name()),
            FEED_TYPE,
            canonical(&finished(&CValue::Obj(feed), &changed, &files))?,
        ),
    ];
    if let Some(e) = evidence {
        let bytes = canonical(&finished(&CValue::Obj(e), &changed, &files))?;
        statements.push((EVIDENCE.to_string(), "application/vnd.fid.release-evidence+json", bytes));
    }

    let row = |c: &Changed| strings(&[("name", &c.name), ("approved_sha256", &c.before), ("sha256", &c.after)]);
    let mut record = Obj::from([(
        "changed_by_signing".into(),
        CValue::Arr(changed.iter().filter(|c| c.before != c.after).map(row).collect()),
    )]);
    if !dropped.is_empty() {
        record.insert("dropped_lines".into(), CValue::Arr(dropped.into_iter().map(CValue::Str).collect()));
    }
    if let Some(a) = approval {
        for (k, v) in [("approver", a.approver), ("presign_digest", a.presign_digest), ("run_id", a.run_id)] {
            record.insert(k.into(), CValue::Str(v));
        }
    }
    record.insert("tag".into(), CValue::Str(format!("v{version}")));
    Ok(Prepared { statements, sums: sums.into_bytes(), record })
}

// ------------------------------------------------------------------ signing

/// A key in memory. `ed25519-dalek` clears it when it is dropped.
pub struct Key(SigningKey);

impl Key {
    /// From the environment variable `name`.
    fn from_env(name: &str) -> Result<Key, SignFail> {
        // What the variable holds is never part of a message.
        let no = |why: &str| SignFail::KeyUnavailable(format!("{name}: {why}"));
        // `--key-env "$KEY"` by mistake gives the key itself.
        let is_name = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
        if name.is_empty() || name.len() > 64 || !name.bytes().all(is_name) {
            let why = "--key-env takes the name of a variable: capital letters, digits and `_`, at most 64";
            return Err(SignFail::KeyUnavailable(why.into()));
        }
        Key::from_pem(&Zeroizing::new(std::env::var(name).map_err(|_| no("the variable is not set"))?)).map_err(no)
    }

    /// From PKCS #8 PEM (RFC 8410). The error does not show what was given.
    pub fn from_pem(pem: &str) -> Result<Key, &'static str> {
        let bad = "not an Ed25519 private key in PKCS #8 PEM";
        let body = pem.trim().strip_prefix("-----BEGIN PRIVATE KEY-----");
        let body = body.and_then(|b| b.strip_suffix("-----END PRIVATE KEY-----")).ok_or(bad)?;
        // Room for all of it from the start: growing would leave copies behind.
        let mut base64 = Zeroizing::new(Vec::with_capacity(body.len()));
        base64.extend(body.bytes().filter(|b| !b.is_ascii_whitespace()));
        let der = Zeroizing::new(fid_sign_core::base64_decode(&base64).ok_or(bad)?);
        const PREFIX: &[u8] = b"\x30\x2e\x02\x01\x00\x30\x05\x06\x03\x2b\x65\x70\x04\x22\x04\x20";
        let seed = der.strip_prefix(PREFIX).and_then(|s| <&[u8; 32]>::try_from(s).ok()).ok_or(bad)?;
        if seed.iter().all(|b| Some(b) == seed.first()) {
            return Err("a test key");
        }
        Ok(Key(SigningKey::from_bytes(seed)))
    }

    fn public(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// The armoured OpenSSH signature of `message` (OpenSSH `PROTOCOL.sshsig`, with SHA-512).
    fn ssh_signature(&self, message: &[u8]) -> String {
        fn field(out: &mut Vec<u8>, data: &[u8]) {
            // Every field here is far below 4 GiB.
            out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
            out.extend_from_slice(data);
        }
        let mut signed = b"SSHSIG".to_vec();
        for part in [SSH_NAMESPACE.as_bytes(), b"", b"sha512", &Sha512::digest(message)] {
            field(&mut signed, part);
        }
        let (mut public, mut signature) = (Vec::new(), Vec::new());
        field(&mut public, b"ssh-ed25519");
        field(&mut public, &self.public());
        field(&mut signature, b"ssh-ed25519");
        field(&mut signature, &self.0.sign(&signed).to_bytes());
        let mut blob = b"SSHSIG\x00\x00\x00\x01".to_vec();
        for part in [&public[..], SSH_NAMESPACE.as_bytes(), b"", b"sha512", &signature] {
            field(&mut blob, part);
        }
        let mut out = String::from("-----BEGIN SSH SIGNATURE-----\n");
        for (i, c) in fid_sign_core::base64_encode(&blob).chars().enumerate() {
            if i > 0 && i % 70 == 0 {
                out.push('\n');
            }
            out.push(c);
        }
        out.push_str("\n-----END SSH SIGNATURE-----\n");
        out
    }
}

impl fid_sign_core::Signer for Key {
    fn algorithm(&self) -> Alg {
        Alg::Ed25519
    }
    fn public_key(&self) -> PublicKey {
        PublicKey::Ed25519(self.public())
    }
    fn sign_pae(&self, pae: &[u8]) -> Result<Vec<u8>, SignError> {
        Ok(self.0.sign(pae).to_bytes().to_vec())
    }
}

/// Where the key comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyFrom {
    Env(String),
    /// A PKCS #11 URI.
    Token(String),
}

/// Which keys may sign.
#[derive(Debug, Clone, Copy)]
pub struct Published<'a> {
    /// The table of `KEYS.md`, checked by [`keys::check`], each with its key.
    pub rows: &'a [(KeyRow, PublicKey)],
    /// Only for the tests of this crate, which have no other keys than [`keys::TEST_KEYS`]. The command
    /// line never sets it.
    pub allow_test_keys: bool,
}

/// What to sign, and with what.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub approval: Option<&'a Path>,
    /// The run of the workflow that is signing.
    pub run_id: Option<&'a str>,
    pub inputs: &'a Path,
    pub class: KeyClass,
    /// Reads the key. Called when nothing else can stop the signing.
    pub key: &'a dyn Fn() -> Result<Key, SignFail>,
    pub published: Published<'a>,
}

/// The output files by name below `--out`.
type Files = Vec<(String, Vec<u8>)>;

/// Everything but the signatures: the statements, `SHA256SUMS` and the record.
pub fn check(r: &Request<'_>) -> Result<Files, SignFail> {
    let p = prepare(r)?;
    let record = to_canonical_bytes(&CValue::Obj(p.record)).map_err(|e| SignFail::Input(e.to_string()))?;
    let mut out: Files = p.statements.into_iter().map(|(name, _, bytes)| (name, bytes)).collect();
    out.extend([(SUMS.to_string(), p.sums), (RECORD.to_string(), record)]);
    Ok(out)
}

/// The statements with their signatures. The key is read last, when nothing else can stop the signing.
pub fn sign(r: &Request<'_>) -> Result<Files, SignFail> {
    let mut p = prepare(r)?;
    let key = (r.key)()?;
    let fingerprint = fid_sign_core::Signer::public_key(&key).fingerprint().to_string();
    if keys::TEST_KEYS.contains(&fingerprint.as_str()) && !r.published.allow_test_keys {
        return Err(SignFail::KeyUnavailable(format!("{fingerprint} is a test key that everybody has")));
    }
    let row = r.published.rows.iter().find(|(row, _)| row.fingerprint == fingerprint && row.status == "active");
    let (row, _) = row.ok_or_else(|| SignFail::KeyUnavailable(format!("KEYS.md has no active key {fingerprint}")))?;
    if row.class != r.class.name() {
        return Err(SignFail::KeyClass(format!("{fingerprint} is a {} key, not a {} key", row.class, r.class.name())));
    }

    p.record.insert("keyid".into(), CValue::Str(fingerprint));
    let record = to_canonical_bytes(&CValue::Obj(p.record)).map_err(|e| SignFail::Input(e.to_string()))?;
    p.statements.push((RECORD.to_string(), "application/vnd.fid.signing-record+json", record));
    let failed = |e: &dyn fmt::Display| SignFail::KeyUnavailable(e.to_string());
    let mut out = Files::new();
    for (name, kind, bytes) in p.statements {
        let envelope = sign_envelope(&bytes, kind, &[&key]).map_err(|e| failed(&e))?;
        let envelope = envelope.to_json().map_err(|e| failed(&e))?;
        out.extend([(name.replace(".json", ".dsse.json"), envelope), (name, bytes)]);
    }
    let signature = key.ssh_signature(&p.sums).into_bytes();
    out.extend([(format!("{SUMS}.sig"), signature), (SUMS.to_string(), p.sums)]);
    Ok(out)
}

/// The key table of `<dir>/KEYS.md`, which has to agree with `<dir>/keys` today.
fn published(dir: &Path) -> Result<Vec<(KeyRow, PublicKey)>, SignFail> {
    let doc = dir.join("KEYS.md");
    let today = keys::today_utc().ok_or_else(|| SignFail::Input("the clock of this computer is wrong".into()))?;
    let first = |e: Vec<keys::KeysError>| SignFail::Input(e.first().map(ToString::to_string).unwrap_or_default());
    keys::check(&dir.join("keys"), &doc, &today).map_err(first)?;
    let text = input::read(&doc).map_err(SignFail::Input)?;
    let mut out = Vec::new();
    for row in keys::parse_doc(&String::from_utf8_lossy(&text)).map_err(first)? {
        let pem = input::read(&dir.join("keys").join(&row.file)).map_err(SignFail::Input)?;
        let der = keys::spki_der(&String::from_utf8_lossy(&pem)).map_err(SignFail::Input)?;
        // The key of the Linux packages is of a kind that signs no statement.
        if let Ok(key) = PublicKey::from_spki_der(&der) {
            out.push((row, key));
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ command line

/// `rel sign` and `rel presign-digest`; `args` begins with the subcommand.
pub fn cli(args: &[String]) -> ExitCode {
    let mut o: BTreeMap<&str, &str> = BTreeMap::new();
    let mut it = args.iter().skip(1).map(String::as_str);
    let known = ["--approval", "--run-id", "--inputs", "--key-env", "--pkcs11", "--key-class", "--keys", "--out"];
    while let Some(key) = it.next() {
        let value = it.next().filter(|v| !v.is_empty());
        match value {
            Some(v) if known.contains(&key) && o.insert(key, v).is_none() => {}
            _ => return usage(),
        }
    }
    let Some(inputs) = o.get("--inputs").map(PathBuf::from) else { return usage() };
    if args.first().map(String::as_str) == Some("presign-digest") {
        if o.len() != 1 {
            return usage();
        }
        return report(presign_digest(&inputs.join("presign")).map(|d| println!("{d}")));
    }
    let only_check = args.first().map(String::as_str) == Some("sign-check");
    let key = match (o.get("--key-env"), o.get("--pkcs11")) {
        (None, None) if only_check => KeyFrom::Env(String::new()),
        _ if only_check => return usage(),
        (Some(v), None) => KeyFrom::Env((*v).to_string()),
        (None, Some(v)) => KeyFrom::Token((*v).to_string()),
        _ => return usage(),
    };
    let class = match o.get("--key-class").copied() {
        // The stricter of the two when the call does not say.
        Some("release") | None => KeyClass::Release,
        Some("nightly") => KeyClass::Nightly,
        _ => return usage(),
    };
    let Some(out) = o.get("--out").map(PathBuf::from) else { return usage() };
    // A signature of an earlier run must not pass for one of this run.
    if std::fs::read_dir(&out).is_ok_and(|mut d| d.next().is_some()) {
        return report(Err(SignFail::Input(format!("{}: has to be new or empty", out.display()))));
    }
    let signed = published(Path::new(o.get("--keys").copied().unwrap_or("."))).and_then(|rows| {
        (if only_check { check } else { sign })(&Request {
            approval: o.get("--approval").map(Path::new),
            run_id: o.get("--run-id").copied(),
            inputs: &inputs,
            class,
            key: &|| match &key {
                KeyFrom::Env(name) => Key::from_env(name),
                KeyFrom::Token(_) => {
                    Err(SignFail::KeyUnavailable("signing with a hardware token is not built yet".into()))
                }
            },
            published: Published { rows: &rows, allow_test_keys: false },
        })
    });
    report(signed.and_then(|files| {
        let files: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
        input::write_files(&out, &files).map_err(SignFail::Input)?;
        files.iter().for_each(|(n, _)| println!("{n}"));
        Ok(())
    }))
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn report(r: Result<(), SignFail>) -> ExitCode {
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(if matches!(e, SignFail::Input(_)) { 2 } else { 1 })
        }
    }
}
