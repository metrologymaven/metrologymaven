//! What the administrator of this computer says ([`Administrator`]; spec node `PLAT.DEPLOY.MCONF`, D-112):
//! the machine settings, with the values that they lock. They count only if nobody but an administrator
//! can change them (D-101).
//!
//! The rules in the file are checked against the settings that this program declares. If the file is
//! there and is not used, because of what is in it or because others can change it, nobody can tell what
//! was to be locked. Then no command runs but those that a person needs to see and mend that ([`READS`]);
//! the help, the version, `fid doctor`, `fid canon` and `fid ctrl` use no setting and do not come here. A file or folder that does not exist
//! is the normal case.
//!
//! What is locked holds for whatever reads a setting in this program ([`FileStore::machine`]), and nobody
//! can change it. A setting that nothing here reads yet, such as those of the viewer, is locked for the
//! programs that do.

use std::sync::OnceLock;

use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::policy::fs::{check_limit_value, check_roots_value, Folders, Roots, LIMIT_KEY, ROOTS_KEY};
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_catalog::{catalog_location, CATALOG_PATH_KEY};
use fid_store::privacy::TELEMETRY_CONSENT_KEY;
use fid_store::settings::{FileStore, MachineSettingsRefused, Scope, SettingsRegistry};

use crate::host::HostError;

/// The code of the [`HostError`] when a machine file that is not used stops the program.
pub const MACHINE_SETTINGS_ERROR: &str = "machine_settings";

/// What an agent is told instead of the reason, which can say where a link leads: to it no folder of a
/// person is named (D-101).
pub(crate) const FOR_AN_AGENT: &str = "The machine settings are not used; a person can see why with `fid doctor`.";

/// The commands that run although the machine file is not used.
const READS: [&str; 4] =
    ["doctor.run_check@1", "doctor.show_report@1", "settings.list_values@1", "settings.show_privacy@1"];

/// What the schema of a setting does not say; the reader of it would refuse the value later.
pub(crate) fn further(key: &str, value: &CValue) -> Result<(), String> {
    // Consent is given by the person whose data it is.
    let off = |v: &CValue| matches!(v, CValue::Obj(o) if o.get("consent") == Some(&CValue::Bool(false)));
    if key == TELEMETRY_CONSENT_KEY && !off(value) {
        return Err("an administrator can switch telemetry off and not on".to_string());
    }
    if key == ROOTS_KEY {
        check_roots_value(value).map_err(|e| e.to_string())?;
    }
    if key == LIMIT_KEY {
        check_limit_value(value).map_err(|e| e.to_string())?;
    }
    if key == CATALOG_PATH_KEY {
        catalog_location(value, std::env::consts::OS, |k| std::env::var_os(k)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// What a person should know about the machine settings, for `fid doctor`: why they are refused, or what
/// in them is ignored. Empty if they are in order or not there.
pub fn machine_settings_findings() -> Vec<String> {
    match Administrator::read() {
        Err(e) => vec![format!("the machine settings could not be checked: {e}")],
        Ok(a) => match (a.stop, a.not_read) {
            (Some(stop), _) => {
                vec![format!("the machine settings are refused, so most commands do not run. {}", stop.0)]
            }
            (None, true) => {
                vec![format!("the machine settings are not read. {}", a.machine.refusal().unwrap_or_default())]
            }
            // On Windows also a file in the folder that was meant for it first.
            (None, false) => a.ignored.into_iter().chain(a.elsewhere).collect(),
        },
    }
}

/// Whether the computer can have a default for the setting `key`; `None` if there is no such setting.
pub fn has_a_default_of_the_computer(key: &str) -> Option<bool> {
    let catalogue = fid_registry_build::workspace_catalogue().ok()?;
    let settings = fid_registry_build::workspace_settings(&catalogue).ok()?;
    settings.get(key).map(|d| d.allows(Scope::Machine))
}

/// The machine settings of this computer, as they were at one moment.
pub(crate) struct Administrator {
    pub machine: FileStore,
    /// Why no command may run but [`READS`].
    pub stop: Option<Stop>,
    /// There is a machine file on a system where none is read yet.
    pub not_read: bool,
    /// What in the file is ignored, for a person.
    pub ignored: Vec<String>,
    /// That there is a file in the folder that was meant for it first; it has no say.
    pub elsewhere: Option<String>,
}

/// See [`Administrator::stop`].
#[derive(Debug, Clone)]
pub(crate) struct Stop(String);

impl Stop {
    /// The refusal of `command`, if it may not run on a port of this kind.
    pub fn refuses(&self, command: &str, port: PortKind) -> Option<BusError> {
        let refused = || BusError::Precondition(PreconditionReason::False, Detail::new(&self.text(port)));
        (!READS.contains(&command)).then(refused)
    }

    pub fn error(&self, port: PortKind) -> HostError {
        HostError::Store {
            code: MACHINE_SETTINGS_ERROR.to_string(),
            detail: self.text(port),
            holder: None,
            advice: None,
        }
    }

    fn text(&self, port: PortKind) -> String {
        let why = match port {
            PortKind::Mcp => FOR_AN_AGENT,
            PortKind::Cli | PortKind::Python | PortKind::Control => &self.0,
        };
        format!(
            "{why} Until that is mended no command runs but fid doctor and fid settings list-values; nothing was run"
        )
    }
}

impl Administrator {
    /// An error only if the program itself is broken.
    pub fn read() -> Result<Administrator, HostError> {
        let mut ignored = Vec::new();
        let checked = match FileStore::machine() {
            // Without a file there is nothing to check, and the settings need not be collected.
            Ok(machine) if machine.has_content() => {
                let settings = declared()?;
                let path = machine.path().display();
                ignored.extend(machine.ignored_names(settings).iter().map(|what| format!("{path}: {what}")));
                machine.check_rules(settings, &further).map(|()| machine)
            }
            read => read,
        };
        Ok(match checked {
            Ok(machine) => Administrator { machine, stop: None, not_read: false, ignored, elsewhere: None },
            Err(why) => {
                let machine = FileStore::refused(&why);
                let not_read = matches!(why, MachineSettingsRefused::NotOnWindowsYet) && machine.path().exists();
                {
                    let elsewhere = matches!(why, MachineSettingsRefused::FormerPlace(..)).then(|| why.to_string());
                    Administrator {
                        machine,
                        stop: why.stops().then(|| Stop(why.to_string())),
                        not_read,
                        ignored,
                        elsewhere,
                    }
                }
            }
        })
    }

    /// The folders of the administrator and those in the settings file `user`, within the limit that the
    /// administrator sets (D-131); the error says why there are none.
    pub fn folders(&self, user: &FileStore) -> Result<Folders, String> {
        match self.machine.refusal() {
            Some(why) => Err(why.to_owned()),
            None => crate::folders::read(user, &self.machine),
        }
    }

    /// The approved folders; with none, why.
    pub fn roots(&self, user: &FileStore) -> Roots {
        self.folders(user).map_or_else(|why| Roots::refused(&why), |folders| folders.roots())
    }
}

/// The settings that this program declares, collected once: a session looks at the machine file again and
/// again.
fn declared() -> Result<&'static SettingsRegistry, HostError> {
    static DECLARED: OnceLock<SettingsRegistry> = OnceLock::new();
    if let Some(settings) = DECLARED.get() {
        return Ok(settings);
    }
    let internal = |e: &dyn std::fmt::Display| HostError::Internal(format!("settings: {e}"));
    let catalogue = fid_registry_build::workspace_catalogue().map_err(|e| internal(&e))?;
    let settings = fid_registry_build::workspace_settings(&catalogue).map_err(|e| internal(&e))?;
    Ok(DECLARED.get_or_init(|| settings))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// What runs while the file is refused, and that an agent is not told where a link leads.
    #[test]
    fn a_stop_refuses_all_but_the_reads() {
        let stop = Stop("/etc/fiducial is not used: it is a link to /home/ada/cfg.".to_string());
        for port in [PortKind::Cli, PortKind::Mcp, PortKind::Python, PortKind::Control] {
            assert!(READS.iter().all(|c| stop.refuses(c, port).is_none()));
            let refused = stop.refuses("project.create_group@1", port).unwrap();
            let text = refused.detail().as_untrusted_str().to_string();
            assert_eq!(text.contains("ada"), port != PortKind::Mcp, "{text}");
            assert!(text.contains("not used") && text.contains("nothing was run"), "{text}");
            assert_eq!(format!("{:?}", stop.error(port)).contains("ada"), port != PortKind::Mcp);
        }
    }
}
