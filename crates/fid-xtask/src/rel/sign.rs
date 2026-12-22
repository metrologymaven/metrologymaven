//! `cargo xtask rel sign`: signs the statements of a release after a person approved it (spec node
//! `ECO.REL.SIGN.CUSTODY`).
//!
//! `--inputs` has two folders:
//!
//! - `presign/`: what the person approved: every unsigned artefact, the SBOMs, `release-gates.json` and,
//!   for an LTS release, `previous-feed.json`. [`presign_digest`] over it has to be the one in
//!   `approval.json` (`rel presign-digest` prints it), and the gate verdict has to be `pass`.
//! - `statements/`: what is signed, written after the systems' own signatures: `SHA256SUMS`,
//!   `sums-statement.json`, `release-manifest.json`, `evidence-statement.json` and `feeds/<channel>.json`.
//!
//! What ties the second to the first:
//!
//! - every statement is of the approved version, and of the channel that the gates were asked for;
//! - the manifest has the approved files, no more and no fewer. A file that no system signs is byte for byte
//!   the approved one. The others ([`changes_when_signed`]) cannot be: `signing-record.json` has their
//!   digests before and after;
//! - `SHA256SUMS`, its statement and the feed have the digests of the manifest. An LTS feed may keep the
//!   other lines of the approved `previous-feed.json`, unchanged.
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
use crate::rel::sbom::is_valid_time;
use crate::rel::sums::{hash_file, is_valid_name, unsummed_kind, KIND_SBOM};
use crate::rel::version::{parse_tag, parse_version, Channel, Version};
use ed25519_dalek::{Signer as _, SigningKey};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_sign_core::{sign_envelope, Alg, PublicKey, SignError};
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
const PREVIOUS_FEED: &str = "previous-feed.json";
/// The statements beside the feeds: file, payload type.
const STATEMENTS: [(&str, &str); 3] = [
    ("sums-statement.json", "application/vnd.fid.release-sums+json"),
    ("release-manifest.json", "application/vnd.fid.release-manifest+json"),
    ("evidence-statement.json", "application/vnd.fid.release-evidence+json"),
];
const FEED_TYPE: &str = "application/vnd.fid.channel-feed+json";

pub const USAGE: &str = "usage: cargo xtask rel sign --approval <approval.json> --run-id <id> --inputs <dir> \
     (--key-env <VAR> | --pkcs11 <uri>) [--key-class release] [--keys <dir of KEYS.md>] --out <dir>\n       \
     cargo xtask rel sign --inputs <dir> (--key-env <VAR> | --pkcs11 <uri>) --key-class nightly \
     [--keys <dir of KEYS.md>] --out <dir>\n       \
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

fn object(path: &Path) -> Result<(Vec<u8>, Obj), SignFail> {
    let bytes = input::read(path).map_err(SignFail::Input)?;
    match parse_with_limits(&bytes, input::MAX_INPUT_BYTES, 32) {
        Ok(CValue::Obj(o)) => Ok((bytes, o)),
        Ok(_) => Err(SignFail::Input(format!("{}: not an object", path.display()))),
        Err(e) => Err(SignFail::Input(format!("{}: {}", path.display(), e.code()))),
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
        let (digest, _) = hash_file(&dir.join(&name)).map_err(|e| SignFail::Input(format!("{name}: {e}")))?;
        out.insert(name, digest.to_string());
    }
    if out.is_empty() {
        return Err(SignFail::Input(format!("{}: no files", dir.display())));
    }
    Ok(out)
}

fn digest_of(files: &Digests) -> Result<String, SignFail> {
    let row = |(name, sha256): (&String, &String)| strings(&[("name", name), ("sha256", sha256)]);
    let bytes = to_canonical_bytes(&CValue::Arr(files.iter().map(row).collect()));
    Ok(digest_bytes(&bytes.map_err(|e| SignFail::Input(e.to_string()))?).to_string())
}

fn strings(rows: &[(&str, &str)]) -> CValue {
    CValue::Obj(rows.iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect())
}

/// The digests of the files in `dir`, by name.
type Digests = BTreeMap<String, String>;

/// What a person approved.
struct Approval {
    version: Version,
    channel: Channel,
    presign_digest: String,
    run_id: String,
    files: Digests,
    /// The lines of the LTS feed before this release, by name.
    lines: BTreeMap<String, CValue>,
}

/// Reads `approval` and compares it with the run and with `presign`.
fn approved(approval: Option<&Path>, run_id: Option<&str>, presign: &Path) -> Result<Approval, SignFail> {
    let no = |why: &str| SignFail::NoApproval(why.to_string());
    let path = approval.ok_or_else(|| no("no approval.json was given"))?;
    if !path.is_file() {
        return Err(no("approval.json is not there"));
    }
    let (_, o) = object(path)?;
    let need = |key: &str| text(&o, key).ok_or_else(|| no(&format!("it has no `{key}`")));
    let (tag, want, approver) = (need("tag")?, need("presign_digest")?, need("approver")?);
    if approver.ends_with("[bot]") {
        return Err(no("the approver is a bot"));
    }
    if approver.eq_ignore_ascii_case(need("started_by")?) {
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

    let files = digests(presign)?;
    let found = digest_of(&files)?;
    if found != want {
        return Err(SignFail::DigestMismatch { approved: want.to_string(), found });
    }
    let (_, gates) = object(&presign.join(GATES))?;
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
    let mut lines = BTreeMap::new();
    if files.contains_key(PREVIOUS_FEED) {
        let (_, feed) = object(&presign.join(PREVIOUS_FEED))?;
        for line in list(&feed, "lines", PREVIOUS_FEED)? {
            let CValue::Obj(o) = line else { continue };
            lines.extend(text(o, "line").map(|name| (name.to_string(), line.clone())));
        }
    }
    let (presign_digest, run_id) = (found, of.to_string());
    Ok(Approval { version, channel, presign_digest, run_id, files, lines })
}

fn list<'a>(o: &'a Obj, key: &str, what: &str) -> Result<&'a [CValue], SignFail> {
    match o.get(key) {
        Some(CValue::Arr(rows)) => Ok(rows),
        _ => Err(SignFail::Input(format!("{what}: `{key}` is not a list"))),
    }
}

/// One payload to sign.
struct Payload {
    /// Below `--out`.
    envelope: String,
    kind: &'static str,
    bytes: Vec<u8>,
}

/// Whether the signature of a system goes into the file: Windows programs and installers, everything of
/// macOS, and `.rpm`. So does the SBOM of such a file, which has its digest.
pub fn changes_when_signed(name: &str, os: &str) -> bool {
    matches!(os, "windows" | "macos") || name.ends_with(".rpm")
}

/// Files that a system's signature changed: name, approved digest, digest.
type Changed = Vec<(String, String, String)>;

/// The digests of the manifest's files (without `sha256:`), compared with the approved ones.
fn manifest_files(manifest: &Obj, approval: Option<&Approval>) -> Result<(Digests, Changed), SignFail> {
    let what = "release-manifest.json";
    let mut os = BTreeMap::new();
    let mut files = Digests::new();
    for row in list(manifest, "artefacts", what)? {
        let CValue::Obj(o) = row else { return Err(SignFail::Input(format!("{what}: a file is not an object"))) };
        let (Some(name), Some(sha256)) = (text(o, "name"), text(o, "sha256")) else {
            return Err(SignFail::Input(format!("{what}: a file without a name or a digest")));
        };
        if files.insert(name.to_string(), sha256.to_string()).is_some() {
            return Err(SignFail::Input(format!("{what}: {name} is there twice")));
        }
        os.insert(name, text(o, "os").unwrap_or(""));
    }
    let Some(approval) = approval else { return Ok((files, Vec::new())) };
    let mut changed = Vec::new();
    for (name, sha256) in &files {
        // Checksums and signatures are made after the approval.
        if unsummed_kind(name).is_some_and(|k| k != KIND_SBOM) {
            continue;
        }
        let before = approval.files.get(name).ok_or_else(|| SignFail::Release(format!("nobody approved {name}")))?;
        let before = before.strip_prefix("sha256:").unwrap_or(before);
        if before == sha256 {
            continue;
        }
        let of = name.strip_suffix(".spdx.json").unwrap_or(name);
        if !os.get(of).is_some_and(|os| changes_when_signed(of, os)) {
            return Err(SignFail::Release(format!("{name} is not the file that was approved")));
        }
        changed.push((name.clone(), before.to_string(), sha256.clone()));
    }
    let gone = approval.files.keys().find(|n| ![GATES, PREVIOUS_FEED].contains(&n.as_str()) && !files.contains_key(*n));
    match gone {
        Some(name) => Err(SignFail::Release(format!("{name} was approved and is not in the release"))),
        None => Ok((files, changed)),
    }
}

/// What the feed says of the release itself has to be what the manifest says.
fn check_latest(what: &str, latest: Option<&CValue>, manifest: &Obj) -> Result<(), SignFail> {
    let differ = |key: &str| SignFail::Release(format!("{what} and release-manifest.json differ in `{key}`"));
    let Some(CValue::Obj(latest)) = latest else { return Err(SignFail::Input(format!("{what}: no latest release"))) };
    for (key, value) in latest {
        if key != "artefacts" && manifest.get(key) != Some(value) {
            return Err(differ(key));
        }
    }
    if latest.get("version").is_none() {
        return Err(differ("version"));
    }
    let known = list(manifest, "artefacts", "release-manifest.json")?;
    for row in list(latest, "artefacts", what)? {
        let CValue::Obj(row) = row else { return Err(differ("artefacts")) };
        // The feed has some of the fields that the manifest has of the same file.
        let same = |k: &CValue| matches!(k, CValue::Obj(k) if row.iter().all(|(key, v)| k.get(key) == Some(v)));
        if ["name", "sha256", "url"].iter().any(|k| text(row, k).is_none()) || !known.iter().any(same) {
            return Err(differ("artefacts"));
        }
    }
    Ok(())
}

/// The feed of the release's channel.
fn check_feed(
    what: &str,
    feed: &Obj,
    manifest: &Obj,
    class: KeyClass,
    approval: Option<&Approval>,
) -> Result<(), SignFail> {
    if text(feed, "signing_key") != Some(class.name()) {
        return Err(SignFail::KeyClass(format!("{what} is not for the {} key", class.name())));
    }
    if text(feed, "channel") != Some(Channel::Lts.name()) {
        return check_latest(what, feed.get("latest"), manifest);
    }
    let mut own = 0;
    for line in list(feed, "lines", what)? {
        let CValue::Obj(o) = line else { return Err(SignFail::Input(format!("{what}: a line is not an object"))) };
        let name = text(o, "line").unwrap_or("");
        if approval.and_then(|a| a.lines.get(name)) == Some(line) {
            continue;
        }
        check_latest(what, o.get("latest"), manifest)?;
        own += 1;
    }
    if own == 1 {
        Ok(())
    } else {
        Err(SignFail::Release(format!("{what} has {own} lines of this release, not one")))
    }
}

/// What is signed, all of it checked.
struct Statements {
    payloads: Vec<Payload>,
    sums: Vec<u8>,
    changed: Changed,
}

/// The statements in `dir`, checked against the key class, the approval and each other.
fn statements(dir: &Path, class: KeyClass, approval: Option<&Approval>) -> Result<Statements, SignFail> {
    let sums = input::read(&dir.join(SUMS)).map_err(SignFail::Input)?;
    // Every file is read once: what was checked is what is signed.
    let (manifest_bytes, manifest) = object(&dir.join("release-manifest.json"))?;
    let bad = |what: &str, why: &str| SignFail::Input(format!("{what}: {why}"));
    let channel_of = |what: &str, o: &Obj| {
        let channel = text(o, "channel").and_then(Channel::parse).ok_or_else(|| bad(what, "no channel"))?;
        if (channel == Channel::Nightly) == (class == KeyClass::Nightly) {
            return Ok(channel);
        }
        Err(SignFail::KeyClass(format!(
            "{what} is of the channel {}; the {} key does not sign it",
            channel.name(),
            class.name()
        )))
    };
    let version_of = |what: &str, version: Option<&str>| {
        let version = version.ok_or_else(|| bad(what, "no version"))?;
        parse_version(version.strip_prefix('v').unwrap_or(version)).map_err(|e| bad(what, &e.to_string()))
    };
    // The release: the approved one, or for a nightly build what its manifest says.
    let channel = channel_of("release-manifest.json", &manifest)?;
    let version = version_of("release-manifest.json", text(&manifest, "version"))?;
    if !channel.allows(&version) {
        return Err(SignFail::Release(format!("{version} is no version of the channel {}", channel.name())));
    }
    if let Some(a) = approval {
        if (a.version, a.channel) != (version, channel) {
            let (approved, on) = (a.version, a.channel.name());
            return Err(SignFail::Release(format!(
                "{version} on {} is not what was approved, {approved} on {on}",
                channel.name()
            )));
        }
    }
    let (files, changed) = manifest_files(&manifest, approval)?;

    let mut payloads = Vec::new();
    for (file, kind) in STATEMENTS {
        if file == "release-manifest.json" {
            payloads.push(Payload {
                envelope: file.replace(".json", ".dsse.json"),
                kind,
                bytes: manifest_bytes.clone(),
            });
            continue;
        }
        let path = dir.join(file);
        // A nightly build has no evidence bundle.
        if class == KeyClass::Nightly && file == "evidence-statement.json" && !path.exists() {
            continue;
        }
        let (bytes, o) = object(&path)?;
        if version_of(file, text(&o, "release"))? != version {
            return Err(SignFail::Release(format!("{file} is not of {version}")));
        }
        if file == "evidence-statement.json" {
            if channel_of(file, &o)? != channel {
                return Err(SignFail::Release(format!("{file} is not of the channel {}", channel.name())));
            }
            if o.get("commit") != manifest.get("commit") {
                return Err(SignFail::Release(format!("{file} and release-manifest.json are of different commits")));
            }
        } else {
            let listed = sums_files(&o)?;
            let lines: String = listed.iter().map(|(name, sha256)| format!("{sha256}  {name}\n")).collect();
            if lines.as_bytes() != sums {
                return Err(SignFail::Release(format!("{SUMS} and {file} do not list the same files")));
            }
            if listed.iter().ne(files.iter().filter(|(name, _)| unsummed_kind(name).is_none())) {
                return Err(SignFail::Release(format!("{file} and release-manifest.json do not have the same files")));
            }
        }
        payloads.push(Payload { envelope: file.replace(".json", ".dsse.json"), kind, bytes });
    }
    let feeds = names(&dir.join("feeds"))?;
    let mut own = false;
    for name in &feeds {
        let what = format!("feeds/{name}");
        let (bytes, o) = object(&dir.join("feeds").join(name))?;
        let of = channel_of(&what, &o)?;
        if *name != format!("{}.json", of.name()) {
            return Err(bad(&what, "it is the feed of another channel"));
        }
        if of != channel {
            return Err(SignFail::Release(format!("{what} is not of the channel {}", channel.name())));
        }
        check_feed(&what, &o, &manifest, class, approval)?;
        payloads.push(Payload { envelope: format!("feeds/{}.dsse.json", of.name()), kind: FEED_TYPE, bytes });
        own = true;
    }
    if !own {
        return Err(bad("feeds", "no feed"));
    }
    Ok(Statements { payloads, sums, changed })
}

/// The files of the checksum statement. It lists them by name, so [`SUMS`] made of them has its order.
fn sums_files(statement: &Obj) -> Result<Digests, SignFail> {
    let bad = || SignFail::Input("sums-statement.json: `artefacts` is not a list of names and digests".into());
    let mut out = Digests::new();
    for row in list(statement, "artefacts", "sums-statement.json")? {
        let CValue::Obj(o) = row else { return Err(bad()) };
        let (name, sha256) = (text(o, "name").ok_or_else(bad)?, text(o, "sha256").ok_or_else(bad)?);
        if out.insert(name.to_string(), sha256.to_string()).is_some() {
            return Err(bad());
        }
    }
    Ok(out)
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
    /// The table of `KEYS.md`, checked by [`keys::check`].
    pub rows: &'a [KeyRow],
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
pub fn sign(r: &Request<'_>) -> Result<Vec<(String, Vec<u8>)>, SignFail> {
    // Nobody is asked for a nightly build; an approval that is given has to be right all the same.
    let approval = match (r.class, r.approval) {
        (KeyClass::Nightly, None) => None,
        _ => Some(approved(r.approval, r.run_id, &r.inputs.join("presign"))?),
    };
    let statements = statements(&r.inputs.join("statements"), r.class, approval.as_ref())?;
    let key = (r.key)()?;
    let fingerprint = fid_sign_core::Signer::public_key(&key).fingerprint().to_string();
    if keys::TEST_KEYS.contains(&fingerprint.as_str()) && !r.published.allow_test_keys {
        return Err(SignFail::KeyUnavailable(format!("{fingerprint} is a test key that everybody has")));
    }
    let row = r.published.rows.iter().find(|row| row.fingerprint == fingerprint && row.status == "active");
    let row = row.ok_or_else(|| SignFail::KeyUnavailable(format!("KEYS.md has no active key {fingerprint}")))?;
    if row.class != r.class.name() {
        return Err(SignFail::KeyClass(format!("{fingerprint} is a {} key, not a {} key", row.class, r.class.name())));
    }

    let failed = |e: &dyn fmt::Display| SignFail::KeyUnavailable(e.to_string());
    let mut out = Vec::new();
    for p in statements.payloads {
        let envelope = sign_envelope(&p.bytes, p.kind, &[&key]).map_err(|e| failed(&e))?;
        out.push((p.envelope, envelope.to_json().map_err(|e| failed(&e))?));
    }
    out.push((format!("{SUMS}.sig"), key.ssh_signature(&statements.sums).into_bytes()));
    if let Some(a) = approval {
        let row = |(name, before, after): &(String, String, String)| {
            strings(&[("name", name), ("approved_sha256", before), ("sha256", after)])
        };
        let mut record =
            BTreeMap::from([("changed_by_signing".into(), CValue::Arr(statements.changed.iter().map(row).collect()))]);
        for (k, v) in [
            ("keyid", fingerprint),
            ("presign_digest", a.presign_digest),
            ("run_id", a.run_id),
            ("tag", format!("v{}", a.version)),
        ] {
            record.insert(k.to_string(), CValue::Str(v));
        }
        let bytes = to_canonical_bytes(&CValue::Obj(record)).map_err(|e| SignFail::Input(e.to_string()))?;
        out.push(("signing-record.json".into(), bytes));
    }
    Ok(out)
}

/// The key table of `<dir>/KEYS.md`, which has to agree with `<dir>/keys` today.
fn published(dir: &Path) -> Result<Vec<KeyRow>, SignFail> {
    let doc = dir.join("KEYS.md");
    let today = keys::today_utc().ok_or_else(|| SignFail::Input("the clock of this computer is wrong".into()))?;
    let first = |e: Vec<keys::KeysError>| SignFail::Input(e.first().map(ToString::to_string).unwrap_or_default());
    keys::check(&dir.join("keys"), &doc, &today).map_err(first)?;
    let text = input::read(&doc).map_err(SignFail::Input)?;
    keys::parse_doc(&String::from_utf8_lossy(&text)).map_err(first)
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
    let key = match (o.get("--key-env"), o.get("--pkcs11")) {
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
        sign(&Request {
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
