//! The policy file of an administrator in this program (spec node `PLAT.DEPLOY.MCONF`).
//!
//! [`managed_policy`] reads it against the settings that this program declares. A file that cannot be
//! used stops the program before anything is run ([`crate::InProcessHost::for_process`]). The values
//! are given to the settings files ([`fid_store::settings::FileStore::with_managed`]), so whatever
//! reads a setting in this program gets them, and nobody can change them. A setting that nothing
//! here reads yet, such as those of the viewer, is locked for the programs that do.

use fid_bus::policy::fs::{check_roots_value, ROOTS_KEY};
use fid_canon::CValue;
use fid_catalog::{catalog_location, CATALOG_PATH_KEY};
use fid_policy::{policy_path, present, ManagedPolicy, SchemaError, SettingsSchema};
use fid_store::privacy::TELEMETRY_CONSENT_KEY;
use fid_store::settings::{validate_value, SettingsRegistry};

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

/// Whether the user of this process may change what belongs to the computer.
fn administrator() -> bool {
    #[cfg(unix)]
    return rustix::process::getuid().is_root();
    // An elevated administrator is then told that the file can be changed, which is true.
    #[cfg(not(unix))]
    return false;
}

/// The policy of this computer; one that locks nothing without a policy file.
pub fn managed_policy() -> Result<ManagedPolicy, HostError> {
    let failed = |detail: String| HostError::Store { code: POLICY_FILE_ERROR.to_string(), detail, holder: None };
    let Some(path) = policy_path(std::env::consts::OS) else {
        // Where a file might be that somebody trusts in. It is only looked for, to say so.
        let folder = std::env::var_os("ProgramData").map(std::path::PathBuf::from);
        let there = folder.is_some_and(|f| f.join("Fiducial").join(fid_policy::POLICY_FILE).exists());
        return Ok(if there { ManagedPolicy::not_read_here() } else { ManagedPolicy::default() });
    };
    // Without a file there is nothing to check, and the settings need not be collected.
    let unread = |e: std::io::Error| failed(format!("the policy file {} cannot be read: {e}", path.display()));
    if !present(&path).map_err(unread)? {
        return Ok(ManagedPolicy::default());
    }
    let internal = |e: &dyn std::fmt::Display| HostError::Internal(format!("settings: {e}"));
    let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| internal(&e))?;
    let settings = fid_registry_build::workspace_settings(&catalogue).map_err(|e| internal(&e))?;
    ManagedPolicy::load(&path, &Declared(settings), administrator()).map_err(|e| failed(e.to_string()))
}
