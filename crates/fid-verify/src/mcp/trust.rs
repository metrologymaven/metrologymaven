//! Whom the person trusts who starts the server. A client has no part in it: a folder with a package can also hold a
//! file that trusts its signer, and whoever chose that file would get a passing report.

use fid_canon::CValue;
use fid_pkg::reader::{HandleTable, PackageOpener, PackageSource, ReadError};
use fid_sign_core::troot::{Keyring, Revocations, TrustRoot};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::Path;

/// The parameters of the commands that a client is not offered, each with the option of the command line.
pub(super) const PARAMETERS: [(&str, &str); 3] =
    [("trust_root", "--trust-root"), ("revoked", "--revoked"), ("keys", "--keys")];
/// Largest file.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// For the command that needs a trust root although nobody is trusted.
const NOBODY: &[u8] = br#"{"keys":[]}"#;
/// Begins the handles of these files. No handle of a client begins like this.
const SCHEME: &str = "trust:";

/// The files, read once when the server starts, by the name of their parameter.
#[derive(Debug, Clone, Default)]
pub struct Trust(BTreeMap<&'static str, Vec<u8>>);

impl Trust {
    /// Reads the file for `option`. `None` if there is no such option.
    pub fn read(&mut self, option: &str, file: &Path) -> Option<Result<(), String>> {
        let (parameter, _) = PARAMETERS.iter().find(|(_, o)| *o == option)?;
        let cannot = |why: String| format!("{option} {}: {why}", file.display());
        if self.0.contains_key(parameter) {
            return Some(Err(format!("{option} is there twice")));
        }
        Some(self.keep(parameter, file).map_err(cannot))
    }

    fn keep(&mut self, parameter: &'static str, file: &Path) -> Result<(), String> {
        let is_file = std::fs::metadata(file).map_err(|e| e.to_string())?.is_file();
        if !is_file {
            return Err("not a file".to_string());
        }
        let mut bytes = Vec::new();
        let open = std::fs::File::open(file).map_err(|e| e.to_string())?;
        open.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("the file is too large".to_string());
        }
        let checked = match parameter {
            "trust_root" => TrustRoot::parse(&bytes).map(drop),
            "revoked" => Revocations::parse(&bytes).map(drop),
            _ => Keyring::parse(&bytes).map(drop),
        };
        checked.map_err(|e| e.to_string())?;
        self.0.insert(parameter, bytes);
        Ok(())
    }

    /// What a report does not say: which of these files there are. A signer whom nobody named is something else than an
    /// unknown one, and without revocations a withdrawn key passes.
    pub(super) fn told(&self) -> String {
        let given = |parameter: &str| self.0.contains_key(parameter);
        let root = match given("trust_root") {
            true => "The person gave a trust root.",
            false => "The person gave NO trust root: no signature is trusted, whoever signed, and the verdict cannot be PASS. Say so.",
        };
        let revoked = match given("revoked") {
            true => "They gave a list of revoked keys.",
            false => "They gave NO list of revoked keys: a signature by a key that was withdrawn is not noticed. Say so with every PASS.",
        };
        format!("{root} {revoked}")
    }

    /// Adds the files to the `arguments` of a command. `takes` says of a parameter whether the command has it, and
    /// whether it is required.
    pub(super) fn add_to(&self, arguments: &mut BTreeMap<String, CValue>, takes: impl Fn(&str) -> (bool, bool)) {
        for (parameter, _) in PARAMETERS {
            let (has, required) = takes(parameter);
            if required || (has && self.0.contains_key(parameter)) {
                arguments.insert(parameter.to_string(), CValue::Str(format!("{SCHEME}{parameter}")));
            }
        }
    }
}

/// What one call can open.
pub(super) struct Files<'a> {
    pub trust: &'a Trust,
    pub packages: HandleTable,
}

impl PackageOpener for Files<'_> {
    fn open_package(&self, handle: &str) -> Result<Box<dyn PackageSource>, ReadError> {
        match handle.strip_prefix(SCHEME) {
            Some(parameter) => {
                Ok(Box::new(Cursor::new(self.trust.0.get(parameter).map_or_else(|| NOBODY.to_vec(), Clone::clone))))
            }
            None => self.packages.open_package(handle),
        }
    }
}
