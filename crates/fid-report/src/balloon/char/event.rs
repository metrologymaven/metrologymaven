//! The one journal event of `report.add_char_balloon@1`.
//!
//! ```json
//! {"kind": "report.add_char_balloon@1", "dialect": "ASME",
//!  "characteristic": {"command": "gdt.create_characteristic@1", ..},
//!  "balloon": {"kind": "report.add_balloon@1", ..}, "result_digest": "sha256:.."}
//! ```
//!
//! `result_digest` is the SHA-256 of the rest of the event in RFC 8785 form. An event with another one
//! is not read, so nothing in it can be changed by itself.
//!
//! The two members are the events that the commands of either domain would have journaled, so each
//! domain reads its half with its own reader.

use super::command::{check_dialect, check_requirement};
use super::{CharBalloonError, ADD_CHAR_BALLOON};
use crate::balloon::register::{canonical_digest, AddEvent};
use crate::doc::model::obj;
use fid_canon::{to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::event::MAX_EVENT_BYTES;
use fid_gdt::chars::cmds::CharEvent;
use fid_gdt::chars::model::Characteristic;
use fid_gdt::chars::spec::types::{dialect_wire, parse_dialect_wire};
use fid_gdt::dmt_flow::roster::Dialect;

/// A created characteristic and its balloon.
#[derive(Debug, Clone, PartialEq)]
pub struct CharBalloonEvent {
    /// The drawing's dialect, as stated.
    pub dialect: Dialect,
    /// Always a [`CharEvent::Create`].
    pub created: CharEvent,
    pub balloon: AddEvent,
}

fn bad(reason: &'static str) -> CharBalloonError {
    CharBalloonError::Event(reason)
}

impl CharBalloonEvent {
    /// The created characteristic.
    pub fn characteristic(&self) -> &Characteristic {
        self.created.characteristic()
    }

    /// The canonical machine form.
    pub fn to_value(&self) -> CValue {
        let text = |t: &str| CValue::Str(t.to_string());
        let members = |digest: CValue| {
            obj([
                ("balloon", self.balloon.to_value()),
                ("characteristic", self.created.to_value()),
                ("dialect", text(dialect_wire(self.dialect))),
                ("kind", text(ADD_CHAR_BALLOON)),
                ("result_digest", digest),
            ])
        };
        let mut rest = members(CValue::Null);
        if let CValue::Obj(m) = &mut rest {
            m.remove("result_digest");
        }
        // The values of the event always have a canonical form; if not, the event is not read back.
        members(canonical_digest(&rest).map_or(CValue::Null, |d| CValue::Str(d.to_string())))
    }

    /// RFC 8785 bytes; `report.bad_params` above the size that replay reads.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, CharBalloonError> {
        let bytes = to_canonical_bytes(&self.to_value()).map_err(|_| bad("encode"))?;
        if bytes.len() > MAX_EVENT_BYTES {
            return Err(CharBalloonError::BadParams("characteristic too large"));
        }
        Ok(bytes)
    }

    /// Reads an event back: exactly its members, a create of the characteristic that the balloon
    /// links to, with a requirement, no other dialect handed down, and the right digest.
    pub fn from_value(v: &CValue) -> Result<CharBalloonEvent, CharBalloonError> {
        let CValue::Obj(m) = v else { return Err(bad("event is not an object")) };
        let (Some(balloon), Some(created), Some(CValue::Str(dialect)), Some(CValue::Str(kind)), 5) =
            (m.get("balloon"), m.get("characteristic"), m.get("dialect"), m.get("kind"), m.len())
        else {
            return Err(bad("event keys"));
        };
        if kind != ADD_CHAR_BALLOON {
            return Err(bad("event kind"));
        }
        let dialect = parse_dialect_wire(dialect).ok_or_else(|| bad("dialect"))?;
        let created = CharEvent::from_value(created).map_err(|_| bad("characteristic"))?;
        let balloon = AddEvent::from_value(balloon).map_err(|_| bad("balloon"))?;
        let parts = created.characteristic().parts();
        if parts.id != balloon.characteristic {
            return Err(bad("the balloon links to another characteristic"));
        }
        check_requirement(&parts.kind, parts.dimension.as_ref(), parts.nominal.as_ref())
            .map_err(|_| bad("characteristic without a requirement"))?;
        check_dialect(dialect, &created).map_err(|_| bad("dialect"))?;
        let event = CharBalloonEvent { dialect, created, balloon };
        let CValue::Obj(again) = event.to_value() else { return Err(bad("encode")) };
        match (again.get("result_digest"), m.get("result_digest")) {
            (Some(CValue::Str(a)), Some(CValue::Str(b))) if a == b => Ok(event),
            _ => Err(bad("result_digest")),
        }
    }
}
