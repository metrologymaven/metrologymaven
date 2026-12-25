//! The journal event of the create and the edit command.
//!
//! ```json
//! {"command": "gdt.create_characteristic@1", "principal": "human", "branch": "working",
//!  "characteristic": {..}, "governing_spec": {..} | null, "plan": "..",
//!  "qpid": {"source": "assigned" | "imported", "text": ".."}}
//! {"command": "gdt.edit_characteristic@1", "principal": "human", "branch": "working",
//!  "characteristic": {..}}
//! ```
//!
//! Both hold the whole characteristic after the change, in RFC 8785 form. The create event also
//! holds the governing spec that was handed down, so there is no second event for it.

use super::{CharError, CREATE_COMMAND, EDIT_COMMAND};
use crate::chars::dprof::store::parse_principal;
use crate::chars::dprof::Branch;
use crate::chars::model::{Characteristic, Wire};
use crate::chars::qpid::{CharIdentity, IdSource, Qpid};
use crate::chars::spec::{types::opt_cvalue, GoverningSpec, PlanId, SpecError};
use fid_canon::CValue;
use fid_io_reg::Principal;
use std::collections::BTreeMap;

/// Largest event, in canonical bytes. A command that would write a larger one is refused.
pub const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;

/// One event of either command. A change that replay re-runs; see [`super::GdtState`].
#[derive(Debug, Clone, PartialEq)]
pub enum CharEvent {
    /// `gdt.create_characteristic@1`.
    Create {
        principal: Principal,
        plan: PlanId,
        identity: CharIdentity,
        characteristic: Characteristic,
        /// What the plan or the tenant handed down.
        governing_spec: Option<Box<GoverningSpec>>,
    },
    /// `gdt.edit_characteristic@1`.
    Edit { principal: Principal, characteristic: Characteristic },
}

fn bad(reason: &'static str) -> CharError {
    CharError::Event { reason }
}

fn s(t: &str) -> CValue {
    CValue::Str(t.to_owned())
}

fn text<'a>(m: &'a BTreeMap<String, CValue>, key: &str) -> Result<&'a str, CharError> {
    match m.get(key) {
        Some(CValue::Str(t)) => Ok(t),
        _ => Err(bad("wrong_type")),
    }
}

fn source_name(source: IdSource) -> &'static str {
    match source {
        IdSource::Imported => "imported",
        IdSource::Assigned => "assigned",
    }
}

/// Reads the identity of a created characteristic.
fn identity(v: Option<&CValue>) -> Result<CharIdentity, CharError> {
    let Some(CValue::Obj(m)) = v else { return Err(bad("wrong_type")) };
    let qpid = Qpid::parse(text(m, "text")?).map_err(|_| bad("bad_qpid"))?;
    let source = match text(m, "source")? {
        "imported" => IdSource::Imported,
        // An assigned identity is a UUIDv7 in its one spelling.
        "assigned" if qpid.as_str() == qpid.uuid().to_string() && qpid.as_str().as_bytes().get(14) == Some(&b'7') => {
            IdSource::Assigned
        }
        _ => return Err(bad("bad_qpid")),
    };
    if m.len() != 2 {
        return Err(bad("fields"));
    }
    Ok(CharIdentity::recorded(qpid, source))
}

impl CharEvent {
    /// Who acted.
    pub fn principal(&self) -> Principal {
        match self {
            CharEvent::Create { principal, .. } | CharEvent::Edit { principal, .. } => *principal,
        }
    }
    /// The branch written.
    pub fn branch(&self) -> Branch {
        Branch::for_principal(self.principal())
    }
    /// The characteristic after the change.
    pub fn characteristic(&self) -> &Characteristic {
        match self {
            CharEvent::Create { characteristic, .. } | CharEvent::Edit { characteristic, .. } => characteristic,
        }
    }
    /// The command.
    pub fn command(&self) -> &'static str {
        match self {
            CharEvent::Create { .. } => CREATE_COMMAND,
            CharEvent::Edit { .. } => EDIT_COMMAND,
        }
    }

    /// The JSON form.
    pub fn to_value(&self) -> CValue {
        let mut m: BTreeMap<String, CValue> = [
            ("branch".to_owned(), s(self.branch().as_str())),
            ("characteristic".to_owned(), self.characteristic().to_value()),
            ("command".to_owned(), s(self.command())),
            ("principal".to_owned(), s(self.principal().as_str())),
        ]
        .into();
        if let CharEvent::Create { plan, identity, governing_spec, .. } = self {
            let qpid = [("source", source_name(identity.source())), ("text", identity.as_str())];
            let qpid = qpid.into_iter().map(|(k, v)| (k.to_owned(), s(v))).collect();
            m.insert("governing_spec".to_owned(), opt_cvalue(governing_spec.as_deref()));
            m.insert("plan".to_owned(), s(plan.as_str()));
            m.insert("qpid".to_owned(), CValue::Obj(qpid));
        }
        CValue::Obj(m)
    }

    /// RFC 8785 bytes; `bad_request` above [`MAX_EVENT_BYTES`].
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, CharError> {
        let bytes = fid_canon::to_canonical_bytes(&self.to_value()).map_err(|_| bad("encode"))?;
        if bytes.len() > MAX_EVENT_BYTES {
            return Err(CharError::BadRequest { reason: "characteristic_too_large" });
        }
        Ok(bytes)
    }

    /// Reads an event strictly: the members of its command and no other, and the branch of its
    /// principal.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<CharEvent, CharError> {
        let v = fid_canon::parse_with_limits(bytes, MAX_EVENT_BYTES, fid_canon::MAX_DEPTH).map_err(|_| bad("json"))?;
        CharEvent::from_value(&v)
    }

    /// Reads the JSON form, as strictly.
    pub fn from_value(v: &CValue) -> Result<CharEvent, CharError> {
        let CValue::Obj(m) = v else { return Err(bad("wrong_type")) };
        let principal = parse_principal(text(m, "principal")?).ok_or_else(|| bad("bad_principal"))?;
        let characteristic = m.get("characteristic").ok_or_else(|| bad("fields"))?;
        let characteristic = Characteristic::from_value(characteristic).map_err(|_| bad("bad_characteristic"))?;
        let (event, members) = match text(m, "command")? {
            CREATE_COMMAND => {
                let plan = PlanId::parse(text(m, "plan")?).ok_or_else(|| bad("bad_plan_id"))?;
                let governing_spec = match m.get("governing_spec") {
                    Some(CValue::Null) => None,
                    Some(v) => {
                        let spec = GoverningSpec::from_cvalue(v, |reason| SpecError::Event { reason });
                        Some(Box::new(spec.map_err(|_| bad("bad_spec"))?))
                    }
                    None => return Err(bad("fields")),
                };
                let identity = identity(m.get("qpid"))?;
                if identity.to_char_id().as_ref() != Some(&characteristic.parts().id) {
                    return Err(bad("id_mismatch"));
                }
                (CharEvent::Create { principal, plan, identity, characteristic, governing_spec }, 7)
            }
            EDIT_COMMAND => (CharEvent::Edit { principal, characteristic }, 4),
            _ => return Err(bad("unknown_command")),
        };
        // Every member was read but the branch; one more member would be an unknown one.
        if m.len() != members || text(m, "branch")? != event.branch().as_str() {
            return Err(bad("fields"));
        }
        Ok(event)
    }
}
