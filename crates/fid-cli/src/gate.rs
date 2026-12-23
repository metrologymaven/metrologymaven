//! The checks before anything is sent (spec node `AUTO.CLI.GATE`).
//!
//! 1. What no terminal does. Motion (M1), signing (S1) and the settings of the administrator
//!    ([`CliMajor::root_config`]) are refused whoever asks, and the message says where that action is done
//!    instead. The class A0 alone closes nothing (D-072).
//! 2. `--dry-run`, only for a command that declares it.
//! 3. Raw paths, by the rule that every surface shares ([`fid_surface::roots`]).
//!
//! The first refusal wins. The bus checks all of this again: the gate exists to answer early and
//! to say where to go, and nothing is allowed because the gate let it through.

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_surface::roots::{gate_path_params, PrincipalKind};
use fid_surface::{Envelope, ErrorCode};
use fid_types::SideEffect;

use crate::dispatch::Gate;
use crate::tree::CliMajor;

/// Where an action is done that a terminal cannot do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// M1.
    ApprovalStation,
    /// S1.
    OutOfBandSigning,
    /// A0, for a setting of the administrator of the computer or the approved folders.
    AdminSettings,
}

impl Hint {
    /// The hint for a command that no terminal may run; `None` for every other. One arm per
    /// class and no wildcard, so that a new class cannot pass unseen.
    pub const fn of(class: SideEffect, root_config: bool) -> Option<Hint> {
        match class {
            SideEffect::A0 if root_config => Some(Hint::AdminSettings),
            SideEffect::M1 => Some(Hint::ApprovalStation),
            SideEffect::S1 => Some(Hint::OutOfBandSigning),
            SideEffect::A0
            | SideEffect::R0
            | SideEffect::R1
            | SideEffect::I1
            | SideEffect::W1
            | SideEffect::W2
            | SideEffect::W3
            | SideEffect::X1
            | SideEffect::D1 => None,
        }
    }

    /// The stable name, in the error details as `hint`.
    pub const fn code(self) -> &'static str {
        match self {
            Hint::ApprovalStation => "approval_station",
            Hint::OutOfBandSigning => "out_of_band_signing",
            Hint::AdminSettings => "admin_settings",
        }
    }

    /// The message. It is fixed, and holds nothing from the command or its parameters.
    pub const fn text(self) -> &'static str {
        match self {
            Hint::ApprovalStation => {
                "motion runs only through the approval station, where a person approves the run; nothing was sent"
            }
            Hint::OutOfBandSigning => {
                "signing runs only through the out-of-band signing path, where a person signs; nothing was sent"
            }
            Hint::AdminSettings => "admin settings are changed only on the settings page of the app; nothing was sent",
        }
    }
}

/// The gate of the `fid` program.
#[derive(Debug, Clone, Copy, Default)]
pub struct PreSend;

impl Gate for PreSend {
    fn class_and_dry_run(&self, major: &CliMajor, dry_run: bool) -> Result<(), Box<Envelope>> {
        let id = major.command_id.as_str();
        if let Some(hint) = Hint::of(major.side_effect, major.root_config) {
            let details = CValue::Obj(BTreeMap::from([("hint".to_owned(), CValue::Str(hint.code().to_owned()))]));
            return Err(Box::new(Envelope::failed(id, ErrorCode::PolicyRefused, hint.text(), Some(details))));
        }
        if dry_run && !major.dry_run {
            let m = "dry_run_unsupported: this command cannot say what it would do; nothing was sent";
            return Err(Box::new(Envelope::failed(id, ErrorCode::DryRunUnsupported, m, None)));
        }
        Ok(())
    }

    fn raw_paths(&self, kind: PrincipalKind, major: &CliMajor, params: &CValue) -> Result<(), Box<Envelope>> {
        let id = major.command_id.as_str();
        let paths = major.params.iter().filter(|p| p.path_like).map(|p| p.name.as_str());
        gate_path_params(kind, id, major.nested_path_like, paths, params).map_err(|e| Box::new(e.to_envelope(id)))
    }
}
