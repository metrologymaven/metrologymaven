//! `cargo xtask rel sign`: signs the statements of a release after a person approved it (spec node
//! `ECO.REL.SIGN.CUSTODY`).
//!
//! `--inputs` has two folders:
//!
//! - `presign/`: what the person approved: every unsigned artefact, the SBOMs and
//!   `release-gates.json`. [`presign_digest`] over it has to be the one in `approval.json`
//!   (`rel presign-digest` prints it), and the gate verdict has to be `pass`.
//! - `statements/`: what is signed, written after the systems' own signatures: `SHA256SUMS`,
//!   `sums-statement.json`, `release-manifest.json`, `evidence-statement.json` and `feeds/<channel>.json`.
//!
//! They have to be of the approved release and agree with each other. The approval covers the unsigned
//! files; that the signed ones were made from them is the workflow's to show (`ECO.REL.PROC.FLOW`).
//!
//! Each statement becomes a DSSE envelope; `SHA256SUMS` gets an OpenSSH signature that `ssh-keygen -Y
//! verify -n fid-release` accepts. Ed25519 only, so the same key and inputs give the same bytes (D0).
//!
//! **Keys.** The release key signs beta, stable and lts and nothing without an approval. The nightly key
//! signs nightly, for which nobody is asked (`release/RUNBOOK.md`), and nothing else. A key is read from
//! an environment variable, after every other check has passed, and is neither written nor printed.
//! A hardware token (`--pkcs11`) is not supported yet and is refused.

use crate::qual::input;
use crate::rel::sbom::is_valid_time;
use crate::rel::sums::{hash_file, is_valid_name};
use crate::rel::version::{parse_tag, parse_version, Channel, Pre, Version};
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
/// The statements beside the feeds: file, payload type.
const STATEMENTS: [(&str, &str); 3] = [
    ("sums-statement.json", "application/vnd.fid.release-sums+json"),
    ("release-manifest.json", "application/vnd.fid.release-manifest+json"),
    ("evidence-statement.json", "application/vnd.fid.release-evidence+json"),
];
const FEED_TYPE: &str = "application/vnd.fid.channel-feed+json";

pub const USAGE: &str = "usage: cargo xtask rel sign --approval <approval.json> --inputs <dir> \
     (--key-env <VAR> | --pkcs11 <uri>) [--key-class release] --out <dir>\n       \
     cargo xtask rel sign --inputs <dir> (--key-env <VAR> | --pkcs11 <uri>) --key-class nightly --out <dir>\n       \
     cargo xtask rel presign-digest --inputs <dir>";

type Obj = BTreeMap<String, CValue>;

/// Why nothing was signed. [`fmt::Display`] gives the line the tool prints; none holds key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignFail {
    /// There is no approval, or it is not a complete one.
    NoApproval(String),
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
    let mut list = Vec::new();
    for name in names(dir)? {
        let (digest, _) = hash_file(&dir.join(&name)).map_err(|e| SignFail::Input(format!("{name}: {e}")))?;
        let row = [("name", name), ("sha256", digest.to_string())];
        list.push(CValue::Obj(row.into_iter().map(|(k, v)| (k.to_string(), CValue::Str(v))).collect()));
    }
    if list.is_empty() {
        return Err(SignFail::Input(format!("{}: no files", dir.display())));
    }
    let bytes = to_canonical_bytes(&CValue::Arr(list)).map_err(|e| SignFail::Input(e.to_string()))?;
    Ok(digest_bytes(&bytes).to_string())
}

/// The version that `approval` allows to sign, after comparing it with `presign`.
fn approved(approval: Option<&Path>, presign: &Path) -> Result<Version, SignFail> {
    let no = |why: &str| SignFail::NoApproval(why.to_string());
    let path = approval.ok_or_else(|| no("no approval.json was given"))?;
    if !path.is_file() {
        return Err(no("approval.json is not there"));
    }
    let (_, o) = object(path)?;
    let need = |key: &str| text(&o, key).ok_or_else(|| no(&format!("it has no `{key}`")));
    let (tag, want) = (need("tag")?, need("presign_digest")?);
    if need("approver")?.ends_with("[bot]") {
        return Err(no("the approver is a bot"));
    }
    if !is_valid_time(need("approved_at")?) {
        return Err(no("`approved_at` is not YYYY-MM-DDThh:mm:ssZ"));
    }
    need("run_id")?;
    let version = parse_tag(tag).map_err(|e| no(&e.to_string()))?;

    let found = presign_digest(presign)?;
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
    Ok(version)
}

/// One payload to sign.
struct Payload {
    /// Below `--out`.
    envelope: String,
    kind: &'static str,
    bytes: Vec<u8>,
}

fn is_nightly(v: &Version) -> bool {
    matches!(v.pre, Some(Pre::Nightly(_)))
}

/// The statements in `dir`, checked against each other, against the key class and against the approved
/// version, and `SHA256SUMS`.
fn statements(dir: &Path, class: KeyClass, approved: Option<&Version>) -> Result<(Vec<Payload>, Vec<u8>), SignFail> {
    let mut out = Vec::new();
    let mut release: Option<Version> = None;
    // A payload of a channel or version, by the key that may sign it.
    let allowed = |what: &str, nightly: bool| {
        if nightly == (class == KeyClass::Nightly) {
            return Ok(());
        }
        let of = if nightly { "nightly" } else { "beta, stable or lts" };
        Err(SignFail::KeyClass(format!("{what} is a {of} payload; the {} key does not sign it", class.name())))
    };
    let mut same = |what: &str, version: Option<&str>| {
        let version = version.ok_or_else(|| SignFail::Input(format!("{what}: no version")))?;
        let v = parse_version(version.strip_prefix('v').unwrap_or(version))
            .map_err(|e| SignFail::Input(format!("{what}: {e}")))?;
        allowed(what, is_nightly(&v))?;
        let first = approved.copied().unwrap_or_else(|| *release.get_or_insert(v));
        if v == first {
            Ok(())
        } else {
            Err(SignFail::Release(format!("{what} is of {v}, not of {first}")))
        }
    };
    for (file, kind) in STATEMENTS {
        let path = dir.join(file);
        // A nightly build has no evidence bundle.
        if class == KeyClass::Nightly && file == "evidence-statement.json" && !path.exists() {
            continue;
        }
        let (bytes, o) = object(&path)?;
        let version = if file == "release-manifest.json" { text(&o, "version") } else { text(&o, "release") };
        same(file, version)?;
        if file != "sums-statement.json" {
            let channel = text(&o, "channel").and_then(Channel::parse);
            let channel = channel.ok_or_else(|| SignFail::Input(format!("{file}: no channel")))?;
            allowed(file, channel == Channel::Nightly)?;
            let version = version.and_then(|v| parse_version(v.strip_prefix('v').unwrap_or(v)).ok());
            if !version.is_some_and(|v| channel.allows(&v)) {
                return Err(SignFail::Release(format!(
                    "{file} names channel {}, not that of its version",
                    channel.name()
                )));
            }
        } else if sums_lines(&o)?.as_bytes() != input::read(&dir.join(SUMS)).map_err(SignFail::Input)? {
            return Err(SignFail::Release(format!("{SUMS} and {file} do not list the same files")));
        }
        out.push(Payload { envelope: file.replace(".json", ".dsse.json"), kind, bytes });
    }
    let feeds = dir.join("feeds");
    for name in names(&feeds)? {
        let what = format!("feeds/{name}");
        let (bytes, o) = object(&feeds.join(&name))?;
        let channel = name.strip_suffix(".json").and_then(Channel::parse);
        let channel = channel.ok_or_else(|| SignFail::Input(format!("{what}: no channel has that name")))?;
        if text(&o, "channel") != Some(channel.name()) {
            return Err(SignFail::Input(format!("{what}: it is the feed of another channel")));
        }
        allowed(&what, channel == Channel::Nightly)?;
        out.push(Payload { envelope: format!("feeds/{}.dsse.json", channel.name()), kind: FEED_TYPE, bytes });
    }
    if !out.iter().any(|p| p.kind == FEED_TYPE) {
        return Err(SignFail::Input(format!("{}: no feed", feeds.display())));
    }
    let sums = input::read(&dir.join(SUMS)).map_err(SignFail::Input)?;
    Ok((out, sums))
}

/// `SHA256SUMS` as the checksum statement has it.
fn sums_lines(statement: &Obj) -> Result<String, SignFail> {
    let bad = || SignFail::Input("sums-statement.json: `artefacts` is not a list of names and digests".into());
    let Some(CValue::Arr(rows)) = statement.get("artefacts") else { return Err(bad()) };
    let mut out = String::new();
    for row in rows {
        let CValue::Obj(o) = row else { return Err(bad()) };
        let (name, sha256) = (text(o, "name").ok_or_else(bad)?, text(o, "sha256").ok_or_else(bad)?);
        out.push_str(&format!("{sha256}  {name}\n"));
    }
    Ok(out)
}

// ------------------------------------------------------------------ signing

/// A key in memory. `ed25519-dalek` clears it when it is dropped.
struct Key(SigningKey);

impl Key {
    /// From the PKCS #8 PEM (RFC 8410) in environment variable `name`.
    fn from_env(name: &str) -> Result<Key, SignFail> {
        // What the variable holds is never part of a message.
        let no = |why: &str| SignFail::KeyUnavailable(format!("{name}: {why}"));
        let pem = Zeroizing::new(std::env::var(name).map_err(|_| no("the variable is not set"))?);
        let bad = || no("not an Ed25519 private key in PKCS #8 PEM");
        let body = pem.trim().strip_prefix("-----BEGIN PRIVATE KEY-----");
        let body = body.and_then(|b| b.strip_suffix("-----END PRIVATE KEY-----")).ok_or_else(bad)?;
        // Room for all of it from the start: growing would leave copies behind.
        let mut base64 = Zeroizing::new(Vec::with_capacity(body.len()));
        base64.extend(body.bytes().filter(|b| !b.is_ascii_whitespace()));
        let der = Zeroizing::new(fid_sign_core::base64_decode(&base64).ok_or_else(bad)?);
        const PREFIX: &[u8] = b"\x30\x2e\x02\x01\x00\x30\x05\x06\x03\x2b\x65\x70\x04\x22\x04\x20";
        let seed = der.strip_prefix(PREFIX).and_then(|s| <&[u8; 32]>::try_from(s).ok()).ok_or_else(bad)?;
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

/// The output files by name below `--out`. The key is read last, when nothing else can stop the signing.
pub fn sign(
    approval: Option<&Path>,
    inputs: &Path,
    class: KeyClass,
    key: &KeyFrom,
) -> Result<Vec<(String, Vec<u8>)>, SignFail> {
    // Nobody is asked for a nightly build; an approval that is given has to be right all the same.
    let version = match (class, approval) {
        (KeyClass::Nightly, None) => None,
        _ => Some(approved(approval, &inputs.join("presign"))?),
    };
    let (payloads, sums) = statements(&inputs.join("statements"), class, version.as_ref())?;
    let key = match key {
        KeyFrom::Env(name) => Key::from_env(name)?,
        KeyFrom::Token(_) => {
            return Err(SignFail::KeyUnavailable("signing with a hardware token is not built yet".into()))
        }
    };
    let failed = |e: &dyn fmt::Display| SignFail::KeyUnavailable(e.to_string());
    let mut out = Vec::new();
    for p in payloads {
        let envelope = sign_envelope(&p.bytes, p.kind, &[&key]).map_err(|e| failed(&e))?;
        out.push((p.envelope, envelope.to_json().map_err(|e| failed(&e))?));
    }
    out.push((format!("{SUMS}.sig"), key.ssh_signature(&sums).into_bytes()));
    Ok(out)
}

// ------------------------------------------------------------------ command line

/// `rel sign` and `rel presign-digest`; `args` begins with the subcommand.
pub fn cli(args: &[String]) -> ExitCode {
    let mut o: BTreeMap<&str, &str> = BTreeMap::new();
    let mut it = args.iter().skip(1).map(String::as_str);
    let known = ["--approval", "--inputs", "--key-env", "--pkcs11", "--key-class", "--out"];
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
    let approval = o.get("--approval").map(Path::new);
    report(sign(approval, &inputs, class, &key).and_then(|files| {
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
