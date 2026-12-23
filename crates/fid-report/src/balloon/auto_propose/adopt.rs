//! Proposals are accepted, by whoever may write (D-072): each becomes one `report.add_char_balloon@1`, all of them or none.

use super::command::{is_on, ProposeEvent};
use super::error::ProposeError;
use super::model::{Origin, Proposal, Proposals};
use crate::balloon::auto_export::COUNT_ATTRIBUTE;
use crate::balloon::auto_parse::ParsedCallout;
use crate::balloon::char::{add_char_balloon, AddCharBalloon, CharBalloon, CharBalloonEnv, CharBalloonError};
use crate::balloon::register::{Balloon, BalloonRegister, Placement};
use crate::balloon::sheet::SheetPoint;
use fid_gdt::chars::cmds::GdtState;
use fid_gdt::chars::model::charac::ExtAttribute;
use fid_gdt::chars::model::{CharacteristicInput, Note, Text};
use fid_gdt::dmt_flow::roster::Dialect;
use fid_io_reg::Principal;
use std::collections::BTreeSet;

/// One accepted proposal, with what was changed in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Accepted {
    pub number: u32,
    /// In place of the ready characteristic. Needed where a proposal has none.
    pub characteristic: Option<CharacteristicInput>,
    pub label: Option<SheetPoint>,
}

impl Accepted {
    /// The proposal as it is.
    pub fn unchanged(number: u32) -> Accepted {
        Accepted { number, characteristic: None, label: None }
    }
}

/// What was decided about a list of proposals.
#[derive(Debug, Clone, PartialEq)]
pub struct Adoption {
    pub plan: String,
    /// The dialect of the drawing. It can be left out if the proposals were made for one.
    pub dialect: Option<Dialect>,
    pub accepted: Vec<Accepted>,
}

/// Runs `report.add_char_balloon@1` for each accepted proposal, in the order of their numbers and
/// with these numbers. If one is refused, nothing has changed, and the error names it.
///
/// `event` is the one of the journal. The list has to be the one that it stands for.
pub fn adopt(
    gdt: &mut GdtState,
    register: &mut BalloonRegister,
    env: &mut CharBalloonEnv<'_, '_>,
    principal: Principal,
    (event, proposals): (&ProposeEvent, &Proposals),
    adoption: Adoption,
) -> Result<Vec<CharBalloon>, ProposeError> {
    if ProposeEvent::new(event.params.clone(), proposals)? != *event {
        return Err(ProposeError::BadParams("the proposals are not those of the event"));
    }
    let Adoption { plan, dialect, mut accepted } = adoption;
    let dialect = match (proposals.dialect, dialect) {
        (Some(a), Some(b)) if a != b => return Err(ProposeError::BadParams("dialect is not that of the proposals")),
        (a, b) => a.or(b),
    };
    let distinct: BTreeSet<u32> = accepted.iter().map(|a| a.number).collect();
    if distinct.is_empty() || distinct.len() != accepted.len() {
        return Err(ProposeError::BadParams("accepted proposals: none, or one twice"));
    }
    accepted.sort_by_key(|a| a.number);

    let (mut new_gdt, mut new_register) = (gdt.clone(), register.clone());
    let mut done = Vec::with_capacity(accepted.len());
    for a in accepted {
        let number = a.number;
        let proposal =
            proposals.proposals.iter().find(|p| p.number == number).ok_or(ProposeError::NotFound("proposal"))?;
        let sheet = proposals.sheets.iter().find(|s| s.sheet == proposal.sheet);
        let same_size = sheet.is_some_and(|s| s.size == env.sheets.bounds(s.sheet));
        if !same_size || is_stale(register, proposals, proposal) {
            return Err(ProposeError::Stale { number });
        }
        let refused = |error| ProposeError::Balloon { number, error: Box::new(error) };
        let dialect = dialect.ok_or_else(|| refused(CharBalloonError::DialectMissing))?;
        let characteristic = a.characteristic.or_else(|| proposal.characteristic.clone());
        let mut characteristic = characteristic.ok_or(ProposeError::Incomplete { number })?;
        let source = source(&proposal.callout, proposal.origin);
        characteristic.ext_attrs.retain(|a| source.iter().all(|s| s.name != a.name));
        characteristic.ext_attrs.extend(source);
        let place = Placement {
            drawing_rev: proposals.drawing_rev,
            sheet: proposal.sheet,
            anchor: proposal.anchor,
            label: a.label.unwrap_or(proposal.label),
            number: Some(number),
            insert: false,
            zone: proposal.zone.clone(),
        };
        let request = AddCharBalloon { dialect, plan: plan.clone(), characteristic, place };
        let made = add_char_balloon(&mut new_gdt, &mut new_register, env, principal, request, false);
        done.push(made.map_err(refused)?);
    }
    *gdt = new_gdt;
    *register = new_register;
    Ok(done)
}

/// Whether the callout got a balloon after the list was made that is not from the list. Another list can have
/// the same callout with another number, and a person can put a balloon there with any free number.
fn is_stale(register: &BalloonRegister, list: &Proposals, p: &Proposal) -> bool {
    let of_list =
        |b: &Balloon| list.proposals.iter().any(|p| (p.number, p.sheet, p.anchor) == (b.number, b.sheet, b.anchor));
    let balloons = register.list(list.drawing_rev);
    let mut later = balloons.iter().filter(|b| b.sheet == p.sheet && !p.balloons.contains(&b.id));
    later.any(|b| is_on(p.callout.bbox, b.anchor) && !of_list(b))
}

/// Where the characteristic comes from, as attributes that go with it into every export: the text as
/// drawn, the area it has on the sheet, its origin, and how many features it names.
pub(super) fn source(callout: &ParsedCallout, origin: Origin) -> Vec<ExtAttribute> {
    let area = callout.bbox;
    let mut out = vec![
        ("drawing_text", callout.raw_text.untrusted_value().as_str().to_string()),
        ("drawing_area", format!("{} {} {} {}", area.x0, area.y0, area.x1, area.y1)),
        ("drawing_origin", origin.as_str().to_string()),
    ];
    if callout.count > 1 {
        out.push((COUNT_ATTRIBUTE, callout.count.to_string()));
    }
    let attribute = |(name, value): (&str, String)| {
        // A text with control characters is kept in its escaped form.
        let value = Note::parse(&value).or_else(|_| Note::parse(&value.escape_debug().to_string())).ok();
        Text::parse(name).ok().map(|name| ExtAttribute { name, value })
    };
    out.into_iter().filter_map(attribute).collect()
}
