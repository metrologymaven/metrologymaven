//! The one journal event of `report.add_char_balloon@1`.
//!
//! ```json
//! {"kind": "report.add_char_balloon@1", "dialect": "ASME",
//!  "characteristic": {"command": "gdt.create_characteristic@1", ..},
//!  "balloon": {"kind": "report.add_balloon@1", ..}}
//! ```
//!
//! The two members are the events that the commands of either domain would have journaled, so each
//! domain reads its half with its own reader.

use super::command::{check_dialect, check_kind};
use super::{CharBalloonError, ADD_CHAR_BALLOON};
use crate::balloon::register::AddEvent;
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
        obj([
            ("balloon", self.balloon.to_value()),
            ("characteristic", self.created.to_value()),
            ("dialect", CValue::Str(dialect_wire(self.dialect).to_string())),
            ("kind", CValue::Str(ADD_CHAR_BALLOON.to_string())),
        ])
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
    /// links to, of a supported kind and with no other dialect handed down.
    pub fn from_value(v: &CValue) -> Result<CharBalloonEvent, CharBalloonError> {
        let CValue::Obj(m) = v else { return Err(bad("event is not an object")) };
        let (Some(balloon), Some(created), Some(CValue::Str(dialect)), Some(CValue::Str(kind)), 4) =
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
        check_kind(&parts.kind).map_err(|_| bad("characteristic kind"))?;
        check_dialect(dialect, &created).map_err(|_| bad("dialect"))?;
        Ok(CharBalloonEvent { dialect, created, balloon })
    }
}
