//! Whom the person trusts who starts the server. A client has no part in it: a folder with a package can also hold a
//! file that trusts its signer, and whoever chose that file would get a passing report.

use super::roots::Roots;
use fid_canon::CValue;
use fid_pkg::reader::{HandleTable, PackageOpener, PackageSource, ReadError};
use fid_sign_core::troot::{Keyring, Revocations, TrustRoot};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

/// The parameters of the commands that a client is not offered, each with the option of the command line.
pub(super) const PARAMETERS: [(&str, &str); 3] =
    [("trust_root", "--trust-root"), ("revoked", "--revoked"), ("keys", "--keys")];
/// Largest file.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Most names on the way to a file.
const MAX_WAY: usize = 1000;
/// For the command that needs a trust root although nobody is trusted.
const NOBODY: &[u8] = br#"{"keys":[]}"#;
/// Begins the handles of these files. No handle of a client begins like this.
const SCHEME: &str = "trust:";

/// One file, read once when the server starts.
#[derive(Debug, Clone)]
struct Given {
    option: &'static str,
    /// Every name on the way to the file, also through links, each with the real path of its folder.
    way: Vec<PathBuf>,
    bytes: Vec<u8>,
}

/// The files by the name of their parameter.
#[derive(Debug, Clone, Default)]
pub struct Trust(BTreeMap<&'static str, Given>);

impl Trust {
    /// Reads the file for `option`. `None` if there is no such option.
    pub fn read(&mut self, option: &str, file: &Path) -> Option<Result<(), String>> {
        let (parameter, option) = PARAMETERS.iter().find(|(_, o)| *o == option)?;
        let cannot = |why: String| format!("{option} {}: {why}", file.display());
        if self.0.contains_key(parameter) {
            return Some(Err(format!("{option} is there twice")));
        }
        Some(self.keep(parameter, option, file).map_err(cannot))
    }

    fn keep(&mut self, parameter: &'static str, option: &'static str, file: &Path) -> Result<(), String> {
        // A client starts the server in a folder of its choice, which can be that of a supplier.
        if !file.is_absolute() {
            return Err(
                "give the whole path: another one depends on the folder in which the server is started".to_string()
            );
        }
        let way = way(file).map_err(|e| e.to_string())?;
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
        self.0.insert(parameter, Given { option, way, bytes });
        Ok(())
    }

    /// Whoever writes the packages must not write these files.
    pub fn outside(&self, roots: &Roots) -> Result<(), String> {
        let inside = |name: &&PathBuf| roots.iter().any(|(_, root)| name.starts_with(root) && name.as_path() != root);
        match self.0.values().find_map(|g| Some((g.option, g.way.iter().find(inside)?))) {
            None => Ok(()),
            Some((option, name)) => Err(format!(
                "{option}: {} is in a folder given with --root, so whoever puts packages there could change whom you trust; keep it elsewhere",
                name.display()
            )),
        }
    }

    pub(super) fn has(&self, parameter: &str) -> bool {
        self.0.contains_key(parameter)
    }

    /// What a report does not say: which of these files there are. A signer whom nobody named is something else than an
    /// unknown one, and without revocations a withdrawn key passes.
    pub(super) fn told(&self) -> String {
        let root = match self.has("trust_root") {
            true => "The person gave a trust root.",
            false => "The person gave NO trust root: no signature is trusted, whoever signed, and the verdict cannot be PASS. Say so.",
        };
        let revoked = match self.has("revoked") {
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
            if required || (has && self.has(parameter)) {
                arguments.insert(parameter.to_string(), CValue::Str(format!("{SCHEME}{parameter}")));
            }
        }
    }
}

/// The names on the way to `file`. Whoever can change one of them, for example a link, can change what the file is.
fn way(file: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut names = Vec::new();
    let mut next = vec![file.to_path_buf()];
    while let Some(path) = next.pop() {
        for part in path.ancestors() {
            let (Some(folder), Some(name)) = (part.parent(), part.file_name()) else { continue };
            let folder = std::fs::canonicalize(folder)?;
            let real = folder.join(name);
            if names.contains(&real) {
                continue;
            }
            if names.len() == MAX_WAY {
                return Err(std::io::Error::other("too many links"));
            }
            if std::fs::symlink_metadata(&real)?.file_type().is_symlink() {
                next.push(folder.join(std::fs::read_link(&real)?));
            }
            names.push(real);
        }
    }
    Ok(names)
}

/// What one call can open.
pub(super) struct Files<'a> {
    pub trust: &'a Trust,
    pub packages: HandleTable,
}

impl PackageOpener for Files<'_> {
    fn open_package(&self, handle: &str) -> Result<Box<dyn PackageSource>, ReadError> {
        match handle.strip_prefix(SCHEME) {
            Some(parameter) => Ok(Box::new(Cursor::new(
                self.trust.0.get(parameter).map_or_else(|| NOBODY.to_vec(), |g| g.bytes.clone()),
            ))),
            None => self.packages.open_package(handle),
        }
    }
}
