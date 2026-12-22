//! `report.add_char_balloon@1`.

use super::{CharBalloonError, CharBalloonEvent};
use crate::balloon::register::{Balloon, BalloonEvent, BalloonRegister, CharacteristicIndex, Placement, RegisterEnv};
use crate::balloon::sheet::{SheetInfo, UuidV7Gen};
use fid_canon::CValue;
use fid_gdt::chars::cmds::{CharEvent, CreateEnv, CreateRequest, GdtState};
use fid_gdt::chars::dprof::{Branch, CharId};
use fid_gdt::chars::model::{
    CharacteristicInput, CharacteristicKind, DimensionSpec, Family, Nominal, ToleranceLimits, Wire,
};
use fid_gdt::chars::spec::types::{dialect_wire, parse_dialect_wire};
use fid_gdt::dmt_flow::roster::Dialect;
use fid_io_reg::Principal;
use std::collections::BTreeMap;

/// The parameters of `report.add_char_balloon@1`.
#[derive(Debug, Clone, PartialEq)]
pub struct AddCharBalloon {
    /// The dialect the drawing is written in.
    pub dialect: Dialect,
    pub plan: String,
    /// The callout as drawn.
    pub characteristic: CharacteristicInput,
    pub place: Placement,
}

/// What the command needs besides the two states it changes.
pub struct CharBalloonEnv<'a, 'b> {
    /// Plans and characteristic identities (`GDT.CHAR.MODEL.CMDS`).
    pub gdt: CreateEnv<'a, 'b>,
    /// Sheet bounds and owning revision (`RPT.BALLOON.SHEET`).
    pub sheets: &'a dyn SheetInfo,
    /// Balloon IDs.
    pub balloon_ids: &'a mut dyn UuidV7Gen,
}

/// The characteristics that a branch of the GDT state sees, as the index of the balloon register.
#[derive(Debug, Clone, Copy)]
pub struct CharsOn<'a>(pub &'a GdtState, pub Branch);

impl CharacteristicIndex for CharsOn<'_> {
    fn contains(&self, c: &CharId) -> bool {
        self.0.get(self.1, c).is_some()
    }
}

/// Only the characteristic that this command is creating.
pub(super) struct Created<'a>(pub &'a CharId);

impl CharacteristicIndex for Created<'_> {
    fn contains(&self, c: &CharId) -> bool {
        c == self.0
    }
}

/// The result: the characteristic, its balloon and the event.
#[derive(Debug, Clone, PartialEq)]
pub struct CharBalloon {
    event: CharBalloonEvent,
    balloon: Balloon,
    dry_run: bool,
}

impl CharBalloon {
    /// The balloon.
    pub fn balloon(&self) -> &Balloon {
        &self.balloon
    }

    /// The event; `None` for a dry run. The balloon register has it in its journal.
    pub fn event(&self) -> Option<&CharBalloonEvent> {
        (!self.dry_run).then_some(&self.event)
    }

    /// The event, also of a dry run.
    pub fn planned(&self) -> &CharBalloonEvent {
        &self.event
    }

    /// The `--json` / MCP result: the members of `gdt.create_characteristic@1`'s result, plus
    /// `balloon` and `dialect`.
    pub fn to_value(&self) -> CValue {
        let text = |t: &str| CValue::Str(t.to_string());
        let mut m: BTreeMap<String, CValue> = BTreeMap::new();
        if let CValue::Obj(created) = self.event.created.to_value() {
            // The event has the same members and the two that only a journal needs.
            m.extend(created.into_iter().filter(|(k, _)| !["command", "principal", "qpid"].contains(&k.as_str())));
        }
        m.insert("balloon".to_string(), self.balloon.to_value());
        m.insert("dialect".to_string(), text(dialect_wire(self.event.dialect)));
        m.insert("dry_run".to_string(), CValue::Bool(self.dry_run));
        CValue::Obj(m)
    }
}

/// The kinds with a tolerance, limits of a length or limits of an angle. For the others (thread,
/// surface texture, welds, quantities of other units, extensions) the model cannot hold what the
/// drawing demands, so a balloon for them would point at an empty requirement. The same holds for a
/// dimension that has deviations, a fit or no tolerance, but no nominal.
pub(super) fn check_requirement(
    kind: &CharacteristicKind,
    dimension: Option<&DimensionSpec>,
    nominal: Option<&Nominal>,
) -> Result<(), CharBalloonError> {
    let unsupported = |kind| Err(CharBalloonError::CharTypeUnsupported { kind });
    match kind {
        CharacteristicKind::Qif(k) if k.family() == Family::Other => return unsupported(k.as_str()),
        CharacteristicKind::Qif(_) => {}
        CharacteristicKind::Extension(_) => return unsupported("Extension"),
    }
    let complete = match dimension.map(|d| &d.limits) {
        None => true,
        Some(ToleranceLimits::Linear(l)) => l.as_limits,
        Some(ToleranceLimits::Angular(l)) => l.as_limits,
        Some(ToleranceLimits::Defined(l)) => l.as_limits,
        Some(ToleranceLimits::Fit(_) | ToleranceLimits::NotToleranced(_)) => false,
    };
    if complete || nominal.is_some_and(|n| n.target.is_some()) {
        Ok(())
    } else {
        Err(CharBalloonError::NominalMissing)
    }
}

/// The stated dialect against the governing spec in the create event.
pub(super) fn check_dialect(given: Dialect, created: &CharEvent) -> Result<(), CharBalloonError> {
    let CharEvent::Create { governing_spec, .. } = created else {
        return Err(CharBalloonError::Event("not a create event"));
    };
    match governing_spec.as_ref().map(|s| s.dialect()) {
        Some(inherited) if inherited != given => Err(CharBalloonError::DialectConflict { given, inherited }),
        _ => Ok(()),
    }
}

/// Creates the characteristic in its plan and places its balloon. `register` is the one of the
/// caller's branch. Checks, in this order: the requirement, the characteristic (`GDT.CHAR.MODEL.CMDS`),
/// the dialect against the governing spec handed down, the balloon (`RPT.BALLOON.REG`). A refusal
/// and a dry run change nothing and journal nothing.
pub fn add_char_balloon(
    gdt: &mut GdtState,
    register: &mut BalloonRegister,
    env: &mut CharBalloonEnv<'_, '_>,
    principal: Principal,
    req: AddCharBalloon,
    dry_run: bool,
) -> Result<CharBalloon, CharBalloonError> {
    let AddCharBalloon { dialect, plan, characteristic, place } = req;
    check_requirement(&characteristic.kind, characteristic.dimension.as_ref(), characteristic.nominal.as_ref())?;
    let create = CreateRequest { plan, characteristic, qpid: None };
    let created = gdt.create(&mut env.gdt, principal, create, true)?.planned().clone();
    check_dialect(dialect, &created)?;

    let id = created.characteristic().parts().id.clone();
    let insert = place.insert;
    let on = RegisterEnv { sheets: env.sheets, chars: &Created(&id) };
    let (balloon, add) = register.plan_add(&on, env.balloon_ids, &place.with(id.clone()))?;
    let event = CharBalloonEvent { dialect, created, balloon: add };
    event.canonical_bytes()?;

    if !dry_run {
        // The trial above ran on the same state, so this succeeds; if not, nothing has changed yet.
        gdt.apply(&event.created, false)?;
        register.commit_add(balloon.clone(), insert);
        register.push_event(BalloonEvent::AddChar(Box::new(event.clone())));
    }
    Ok(CharBalloon { event, balloon, dry_run })
}

/// The numbers of the characteristic model, and those that a drawing in inches prints.
const NUMBER: &str = r"^[+-]?[0-9]+(\.[0-9]+)?$";
const PRINTED: &str = r"^[+-]?([0-9]+(\.[0-9]+)?|\.[0-9]+)$";

/// The schema of the characteristic model for what stands on a drawing: `.5000` is a number there.
pub(super) fn as_printed(schema: CValue) -> CValue {
    match schema {
        CValue::Str(s) if s == NUMBER => CValue::Str(PRINTED.to_owned()),
        CValue::Obj(o) => CValue::Obj(o.into_iter().map(|(k, v)| (k, as_printed(v))).collect()),
        CValue::Arr(a) => CValue::Arr(a.into_iter().map(as_printed).collect()),
        other => other,
    }
}

/// The same characteristic with the zero that the model wants in front of the point of each quantity.
fn with_zeros(v: &CValue) -> CValue {
    match v {
        CValue::Obj(o) => {
            let quantity = o.len() == 2 && o.contains_key("unit");
            let part = |(k, v): (&String, &CValue)| {
                let v = match v {
                    CValue::Str(s) if quantity && k == "text" && s.trim_start_matches(['+', '-']).starts_with('.') => {
                        CValue::Str(s.replacen('.', "0.", 1))
                    }
                    v => with_zeros(v),
                };
                (k.clone(), v)
            };
            CValue::Obj(o.iter().map(part).collect())
        }
        CValue::Arr(a) => CValue::Arr(a.iter().map(with_zeros).collect()),
        other => other.clone(),
    }
}

const PARAMS: [&str; 10] =
    ["anchor", "characteristic", "dialect", "drawing_rev", "label", "mode", "number", "plan", "sheet", "zone"];

impl AddCharBalloon {
    /// Reads `{plan, dialect, characteristic, drawing_rev, sheet, anchor, label, number?, mode?,
    /// zone?}`. An absent or null dialect is `report.dialect_missing`.
    pub fn from_value(v: &CValue) -> Result<AddCharBalloon, CharBalloonError> {
        let CValue::Obj(m) = v else { return Err(CharBalloonError::BadParams("params must be an object")) };
        if m.keys().any(|k| !PARAMS.contains(&k.as_str())) {
            return Err(CharBalloonError::BadParams("unknown parameter"));
        }
        let dialect = match m.get("dialect") {
            None | Some(CValue::Null) => return Err(CharBalloonError::DialectMissing),
            Some(CValue::Str(t)) => parse_dialect_wire(t).ok_or(CharBalloonError::BadParams("dialect"))?,
            Some(_) => return Err(CharBalloonError::BadParams("dialect")),
        };
        let Some(CValue::Str(plan)) = m.get("plan") else { return Err(CharBalloonError::BadParams("plan")) };
        let place = Placement::from_params(m)?;
        let input = m.get("characteristic").ok_or(CharBalloonError::BadParams("characteristic"))?;
        let characteristic =
            CharacteristicInput::from_value(&with_zeros(input)).map_err(|e| CharBalloonError::Char(e.into()))?;
        Ok(AddCharBalloon { dialect, plan: plan.clone(), characteristic, place })
    }
}

/// The wire form of [`add_char_balloon`].
pub fn execute(
    gdt: &mut GdtState,
    register: &mut BalloonRegister,
    env: &mut CharBalloonEnv<'_, '_>,
    principal: Principal,
    params: &CValue,
    dry_run: bool,
) -> Result<CharBalloon, CharBalloonError> {
    add_char_balloon(gdt, register, env, principal, AddCharBalloon::from_value(params)?, dry_run)
}
