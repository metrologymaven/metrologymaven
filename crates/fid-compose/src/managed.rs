//! What the administrator of this computer says ([`Administrator`]): the policy file (spec node
//! `PLAT.DEPLOY.MCONF`) and the machine settings. Both count only if nobody but an administrator can
//! change them (D-101), and what is read is what was checked (`fid_store::settings`).
//!
//! **The policy** is read against the settings that this program declares. A file that is not used,
//! because of what is in it or because others can change it, stops the program before anything is run
//! ([`crate::InProcessHost::for_process`]). Its values are given to the settings files
//! ([`FileStore::with_managed`]), so whatever reads a setting in this program gets them, and nobody can
//! change them. A setting that nothing here reads yet, such as those of the viewer, is locked for the
//! programs that do.
//!
//! **Machine settings that are not used** do not take the policy with them, and the policy does not let
//! them in: the store then holds the values of the policy and the reason ([`FileStore::refused`]), and
//! what needs another machine setting stops with that reason.

use std::io::ErrorKind;
use std::path::Path;

use fid_bus::policy::fs::{check_roots_value, Roots, ROOTS_KEY};
use fid_canon::CValue;
use fid_catalog::{catalog_location, CATALOG_PATH_KEY};
use fid_policy::{ManagedPolicy, PolicyError, PolicyWarning, SchemaError, SettingsSchema, POLICY_FILE};
use fid_store::privacy::TELEMETRY_CONSENT_KEY;
use fid_store::settings::{
    read_machine_file, user_config_dir, validate_value, FileStore, MachineSettingsRefused, Scope, SettingsRegistry,
    Sources,
};

use crate::host::HostError;

/// The code of the [`HostError`] for a policy file that cannot be used.
pub const POLICY_FILE_ERROR: &str = "policy_file";

struct Declared(SettingsRegistry);

impl SettingsSchema for Declared {
    fn knows(&self, key: &str) -> bool {
        self.0.get(key).is_some()
    }

    fn validate(&self, key: &str, value: &CValue) -> Result<CValue, SchemaError> {
        let declared = self.0.get(key).ok_or(SchemaError::UnknownKey)?;
        validate_value(declared.schema(), value).map_err(|e| SchemaError::BadValue(e.to_string()))?;
        // Consent is given by the person whose data it is.
        let off = |v: &CValue| matches!(v, CValue::Obj(o) if o.get("consent") == Some(&CValue::Bool(false)));
        if key == TELEMETRY_CONSENT_KEY && !off(value) {
            return Err(SchemaError::BadValue("a policy can switch telemetry off and not on".to_string()));
        }
        // What the schema of a setting does not say; the reader of it would refuse the value later.
        if key == ROOTS_KEY {
            check_roots_value(value).map_err(|e| SchemaError::BadValue(e.to_string()))?;
        }
        if key == CATALOG_PATH_KEY {
            catalog_location(value, std::env::consts::OS, |k| std::env::var_os(k))
                .map_err(|e| SchemaError::BadValue(e.to_string()))?;
        }
        Ok(value.clone())
    }
}

/// The policy file and the machine settings of this computer, as they were at one moment.
pub(crate) struct Administrator {
    pub policy: ManagedPolicy,
    /// The machine settings with the values of the policy.
    pub machine: FileStore,
}

impl Administrator {
    /// An error if there is a policy that cannot be used, or if the machine settings are of a version
    /// that may hold locks this one does not know (D-112 rule 3).
    pub fn read() -> Result<Administrator, HostError> {
        let policy = managed_policy()?;
        let machine = match FileStore::machine() {
            Err(why @ MachineSettingsRefused::OtherFormat(..)) => return Err(stopped(why.to_string())),
            read => read.unwrap_or_else(|why| FileStore::refused(&why)),
        };
        let machine = machine.with_managed(policy.locked().clone());
        Ok(Administrator { policy, machine })
    }

    /// The approved folders; with none, why.
    pub fn roots(&self) -> Roots {
        self.approved().unwrap_or_else(|why| Roots::refused(&why))
    }

    fn approved(&self) -> Result<Roots, String> {
        // What the policy says about them does not depend on the settings.
        if let (None, Some(why)) = (self.machine.managed(ROOTS_KEY), self.machine.refusal()) {
            return Err(why.to_owned());
        }
        // The user settings cannot approve a folder; without a folder of their own they count as empty.
        let user = user_config_dir(std::env::consts::OS, |k| std::env::var_os(k)).unwrap_or_default();
        let user = FileStore::new(Scope::User, user).map_err(|e| e.to_string())?;
        let file = self.machine.path().display();
        let (roots, warnings) = Roots::from_settings(&Sources { project: None, user: &user, machine: &self.machine })
            .map_err(|e| format!("{file} is not used: {e}"))?;
        match warnings.iter().find(|w| w.scope == Scope::Machine && w.key.as_deref() == Some(ROOTS_KEY)) {
            Some(w) => Err(format!("{file} is not used: {w}")),
            None => Ok(roots),
        }
    }
}

/// The program must not start.
fn stopped(detail: String) -> HostError {
    HostError::Store { code: POLICY_FILE_ERROR.to_string(), detail, holder: None }
}

/// The policy of this computer; one that locks nothing without a policy file.
pub fn managed_policy() -> Result<ManagedPolicy, HostError> {
    let (path, bytes) = match read_machine_file(POLICY_FILE) {
        Ok((path, Some(bytes))) => (path, bytes),
        Ok((_, None)) => return Ok(ManagedPolicy::default()),
        Err(why) => return without_policy(&why).ok_or_else(|| stopped(format!("the policy file: {why}"))),
    };
    let internal = |e: &dyn std::fmt::Display| HostError::Internal(format!("settings: {e}"));
    let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| internal(&e))?;
    let settings = fid_registry_build::workspace_settings(&catalogue).map_err(|e| internal(&e))?;
    ManagedPolicy::parse(&bytes, &Declared(settings)).map_err(|fault| stopped(PolicyError { path, fault }.to_string()))
}

/// The policy where the check refused the file or a folder on the way to it, if the program can go on.
/// `None` if there is a policy, or if nobody can tell: what it locks must not be lost.
fn without_policy(why: &MachineSettingsRefused) -> Option<ManagedPolicy> {
    let beside = fid_store::settings::machine_config_dir().map(|p| p.with_file_name(POLICY_FILE));
    if matches!(why, MachineSettingsRefused::NotChecked(_) | MachineSettingsRefused::UnknownFolder) {
        // Windows, where nothing is read yet. A file is only looked for, to say so; also in the folder
        // where most programs keep such files.
        let data = std::env::var_os("ProgramData").map(|f| Path::new(&f).join("Fiducial").join(POLICY_FILE));
        let there = [beside, data].into_iter().flatten().any(|p| p.exists());
        let not_read = || ManagedPolicy::none_with(PolicyWarning::NotReadHere);
        return Some(if there { not_read() } else { ManagedPolicy::default() });
    }
    // Others can change the folder, and there is no policy in it. The machine settings are not used
    // either, so no folder is approved; what needs none goes on (D-101).
    let missing = || ManagedPolicy::none_with(PolicyWarning::MayBeMissing(why.to_string()));
    (!present(&beside?).ok()?).then(missing)
}

/// Whether there is something at `path`, usable or not. A folder that is a link leading nowhere, such
/// as a share that is not there now, is an error: nobody knows what it holds.
fn present(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Ok(true),
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    for folder in path.ancestors().skip(1).filter(|f| !f.as_os_str().is_empty()) {
        if std::fs::symlink_metadata(folder).is_ok() {
            // Fails for a link that leads nowhere.
            return std::fs::metadata(folder).map(|_| false);
        }
    }
    Ok(false)
}
