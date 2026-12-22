//! The register of measuring instruments and hand gauges (`UNC.INST.LIB.REG`).
//!
//! | Command | Class |
//! |---|---|
//! | `unc.add_instrument@1`, `unc.update_instrument@1`, `unc.retire_instrument@1` | W2 |
//! | `unc.import_instrument@1` | W2, as entries that are added or updated |
//! | `unc.list_instrument@1`, `unc.show_instrument@1` | R0 |
//!
//! **An entry is its history.** Each accepted change adds the whole state of the entry with the date it
//! takes effect, who made it and its digest. Nothing is changed or removed afterwards, so a reading is
//! judged by the state of the day it was taken on ([`InstrumentRegister::at`]). A change cannot take effect
//! before the one that is in the register already.
//!
//! **A mistake** is corrected by an update that names the digest of the wrong state (`corrects`) and states the
//! whole entry anew. Nothing is taken from the wrong state, so nothing of it can stay unseen. The new one takes
//! its place between the states before and after it. The wrong one stays in the history and is never in force.
//! A later state that repeats the mistake has to be corrected too, and the answer names the later ones.
//!
//! **Dates are given.** No command reads a clock. An entry without a date of its own begins with its
//! calibration, and without one it says nothing about when it began.
//!
//! **Who.** A person can enter a calibration, and so can an agent or a script. Every state says which it
//! was, and so does every answer that rests on it.
//!
//! **Uncertainty.** An entry can name an imported instrument model (`UNC.INST.SCHEMA`). The register keeps
//! its digest and says nothing about whether the model is accepted.
//!
//! **Not here yet.** The leaf wants one register for all projects of a site. This one belongs to the journal
//! that its events are in, so that a project has the calibrations that it used. Entries can be taken over from
//! a list, and each state then shows its origin.

use crate::echo;
use fid_canon::{digest, CValue};
use fid_num::kdec::Decimal;
use fid_registry::{CommandDef, DefError, QuantityCatalogue};
use fid_types::text::is_forbidden_char;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const ADD_INSTRUMENT: &str = "unc.add_instrument@1";
pub const UPDATE_INSTRUMENT: &str = "unc.update_instrument@1";
pub const RETIRE_INSTRUMENT: &str = "unc.retire_instrument@1";
pub const LIST_INSTRUMENT: &str = "unc.list_instrument@1";
pub const SHOW_INSTRUMENT: &str = "unc.show_instrument@1";
/// Takes entries over with [`InstrumentRegister::take_over`]. Its events are those of adding and updating.
pub const IMPORT_INSTRUMENT: &str = "unc.import_instrument@1";

/// Longest entry ID, in bytes.
pub const MAX_ID_BYTES: usize = 128;
/// Longest text of an entry, in bytes.
pub const MAX_TEXT_BYTES: usize = 4096;
/// The kinds of an entry.
pub const KINDS: [&str; 8] = ["cmm", "arm", "tracker", "scanner", "hand_gauge", "indicator", "env_sensor", "other"];
/// Before every date of the calendar in use here.
const ALWAYS: &str = "0001-01-01";
/// Most significant digits of a resolution, so that it is exact in every comparison.
const MAX_DIGITS: u128 = 1_000_000_000;
/// The fields that hold text of the user.
const TEXTS: [&str; 5] = ["name", "make", "model", "serial", "certificate"];
/// The fields that say where a state was taken over from.
const ORIGIN: [&str; 3] = ["origin", "origin_digest", "taken_on"];

type Fields = BTreeMap<String, CValue>;

/// A refusal. Nothing is journaled then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    BadParams(&'static str),
    EntryExists(String),
    EntryNotFound(String),
    InvalidResolution,
    InvalidRange,
    /// The instrument model of that name is not imported, or has another digest.
    ProfileNotFound(String),
    TextTooLong(&'static str),
    /// The entry has a state from a later date.
    EffectiveTooEarly(String),
    /// A correction would begin after the next state.
    EffectiveTooLate(String),
    /// A correction does not say from when on it counts; the day of the mistake.
    CorrectionWithoutDate(String),
    /// The entry is retired.
    Retired(String),
    /// A stored event does not follow from the ones before it.
    StoreInvalid(&'static str),
}

impl RegisterError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadParams(_) => "bad_params",
            Self::EntryExists(_) => "entry_exists",
            Self::EntryNotFound(_) => "entry_not_found",
            Self::InvalidResolution => "invalid_resolution",
            Self::InvalidRange => "invalid_range",
            Self::ProfileNotFound(_) => "profile_not_found",
            Self::TextTooLong(_) => "text_too_long",
            Self::EffectiveTooEarly(_) => "effective_too_early",
            Self::EffectiveTooLate(_) => "effective_too_late",
            Self::CorrectionWithoutDate(_) => "effective_required",
            Self::Retired(_) => "entry_retired",
            Self::StoreInvalid(_) => "store_invalid",
        }
    }
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            Self::BadParams(what) | Self::TextTooLong(what) | Self::StoreInvalid(what) => write!(f, "{code}: {what}"),
            Self::EntryExists(id) | Self::EntryNotFound(id) | Self::Retired(id) => write!(f, "{code}: {}", echo(id)),
            Self::ProfileNotFound(id) => write!(f, "{code}: no instrument model {} is imported", echo(id)),
            Self::InvalidResolution => {
                write!(
                    f,
                    "{code}: a positive number below 10000 of at most nine digits with a unit is expected, for example 0.01mm"
                )
            }
            Self::InvalidRange => {
                write!(f, "{code}: the lower and then the higher end are expected, for example 0mm:150mm, of the kind of the resolution")
            }
            Self::EffectiveTooEarly(last) => write!(
                f,
                "{code}: the entry has a state from {last}, and a change cannot go before it; give that date or a later \
                 one as effective, or name the state with corrects if it is wrong"
            ),
            Self::CorrectionWithoutDate(day) => write!(
                f,
                "{code}: a correction needs effective, the day from which on it counts; the state that is corrected \
                 counts from {day}, which is the usual answer"
            ),
            Self::EffectiveTooLate(next) => {
                write!(f, "{code}: the next state of the entry begins on {next}, and a correction cannot begin after it")
            }
        }
    }
}

impl std::error::Error for RegisterError {}

type Result<T> = std::result::Result<T, RegisterError>;

/// Whether a calibration covers a date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalibrationStatus {
    Ok,
    Overdue,
    /// The date is before that of the calibration.
    NotYet,
    /// No due date is recorded.
    Unknown,
}

impl CalibrationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Overdue => "overdue",
            Self::NotYet => "not_yet",
            Self::Unknown => "unknown",
        }
    }
}

/// One state of an entry, in force from `effective` until the next one.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryState {
    effective: String,
    by: (String, String),
    fields: Fields,
    /// The digest of the state that this one takes the place of.
    corrects: Option<Digest>,
    /// Another state took its place. It was never in force.
    corrected: bool,
    /// Its place in the history. A correction has that of the mistake.
    place: usize,
    digest: Digest,
}

fn get<'a>(fields: &'a Fields, key: &str) -> Option<&'a str> {
    match fields.get(key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

impl EntryState {
    /// The digest that corrections and answers name this state by.
    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    fn new(id: &str, effective: &str, by: (String, String), fields: Fields, corrects: Option<Digest>) -> Result<Self> {
        let whole = obj([
            ("id", text(id)),
            ("effective", text(effective)),
            ("by", principal(&by)),
            ("state", CValue::Obj(fields.clone())),
            ("corrects", corrects.map_or(CValue::Null, |d| text(d.as_str()))),
        ]);
        let digest = digest(&whole).map_err(|_| RegisterError::StoreInvalid("state"))?;
        let digest = Digest::from_bytes(digest.0);
        Ok(Self { effective: effective.to_owned(), by, fields, corrects, corrected: false, place: 0, digest })
    }
    /// The first date on which it is in force.
    pub fn effective(&self) -> &str {
        &self.effective
    }
    /// The kind and the name of the principal that entered it.
    pub fn by(&self) -> (&str, &str) {
        (&self.by.0, &self.by.1)
    }
    pub fn is_retired(&self) -> bool {
        get(&self.fields, "status") == Some("retired")
    }
    /// Number and unit of the resolution, as they were given.
    pub fn resolution(&self) -> Option<(&str, &str)> {
        split(get(&self.fields, "resolution")?)
    }
    /// The date of the calibration. An entry with a due date alone does not say from when on it is calibrated.
    pub fn calibrated_on(&self) -> Option<&str> {
        get(&self.fields, "calibrated_on")
    }
    /// The last date that the calibration covers.
    pub fn calibration_due(&self) -> Option<&str> {
        get(&self.fields, "cal_due")
    }
    /// The digest of the instrument model that the entry names.
    pub fn profile(&self) -> Option<Digest> {
        Digest::parse(get(&self.fields, "profile")?).ok()
    }
    /// Whether the calibration covers `date` (`YYYY-MM-DD`).
    pub fn calibration(&self, date: &str) -> CalibrationStatus {
        match self.calibration_due() {
            _ if self.calibrated_on().is_some_and(|on| date < on) => CalibrationStatus::NotYet,
            None => CalibrationStatus::Unknown,
            Some(due) if date > due => CalibrationStatus::Overdue,
            Some(_) => CalibrationStatus::Ok,
        }
    }

    fn to_value(&self) -> CValue {
        let mut out = self.fields.clone();
        out.insert("effective".into(), text(&self.effective));
        out.insert("entered_by".into(), principal(&self.by));
        out.insert("digest".into(), text(self.digest.as_str()));
        out.insert("corrected".into(), CValue::Bool(self.corrected));
        if let Some(corrects) = &self.corrects {
            out.insert("corrects".into(), text(corrects.as_str()));
        }
        CValue::Obj(out)
    }
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn principal(by: &(String, String)) -> CValue {
    obj([("kind", text(&by.0)), ("id", text(&by.1))])
}

/// Number and unit of `0.01mm`.
fn split(quantity: &str) -> Option<(&str, &str)> {
    let end = quantity.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-')))?;
    quantity.split_at_checked(end)
}

/// A day that is in the calendar, as `YYYY-MM-DD`. Such texts sort like the days.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    let number = |from: usize, to: usize| {
        let digits = b.get(from..to).filter(|d| d.iter().all(u8::is_ascii_digit))?;
        Some(digits.iter().fold(0_u32, |v, c| v * 10 + u32::from(c - b'0')))
    };
    if b.len() != 10 || b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
        return false;
    }
    let (Some(y), Some(m), Some(d)) = (number(0, 4), number(5, 7), number(8, 10)) else { return false };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let long = match m {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    y > 0 && (1..=long).contains(&d)
}

/// What a command looks up outside the register.
pub struct RegisterEnv<'a> {
    pub units: &'a dyn QuantityCatalogue,
    /// The digest of the imported instrument model of this name (`im:<name>@<semver>[#digest]`).
    pub models: &'a dyn Fn(&str) -> Option<Digest>,
    /// Kind and name of the caller, from the bus.
    pub by: (&'a str, &'a str),
}

impl RegisterEnv<'_> {
    /// The kind of a quantity, and its number as an exact multiple of the SI unit: sign, numerator and
    /// denominator. π is a fraction here.
    fn exact(&self, quantity: &str) -> Option<(String, bool, u128, u128)> {
        let (number, unit) = split(quantity)?;
        let number =
            Decimal::parse(number).ok().filter(|d| d.coeff() < MAX_DIGITS && (-12..=6).contains(&d.exp10()))?;
        let kind = self.units.kind_names().into_iter().find(|k| self.units.accepts(k, unit))?.to_owned();
        let factor = self.units.factor(unit)?;
        let ten = |e: i32| 10_u128.checked_pow(u32::try_from(e).unwrap_or(0));
        let num = number.coeff().checked_mul(ten(number.exp10())?)?.checked_mul(factor.ratio.num().into())?;
        let den = ten(-number.exp10())?.checked_mul(factor.ratio.den().into())?;
        // 355/113 differs from π by less than 1e-7 of it. The ends of a range are further apart than that.
        let (num, den) = if factor.times_pi { (num.checked_mul(355)?, den.checked_mul(113)?) } else { (num, den) };
        Some((kind, number.is_negative(), num, den))
    }

    fn check_range(&self, range: &str, kind: &str) -> Result<()> {
        let ends = range.split_once(':').and_then(|(lo, hi)| Some((self.exact(lo)?, self.exact(hi)?)));
        let (lo, hi) = ends.ok_or(RegisterError::InvalidRange)?;
        let side = |v: &(String, bool, u128, u128), other: &(String, bool, u128, u128)| {
            let v = i128::try_from(v.2.checked_mul(other.3)?).ok()?;
            Some(v)
        };
        let (a, b) = side(&lo, &hi).zip(side(&hi, &lo)).ok_or(RegisterError::InvalidRange)?;
        let (a, b) = (if lo.1 { -a } else { a }, if hi.1 { -b } else { b });
        if lo.0 != kind || hi.0 != kind || a >= b {
            return Err(RegisterError::InvalidRange);
        }
        Ok(())
    }
}

/// The entries of one branch, rebuilt from its events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InstrumentRegister {
    entries: BTreeMap<String, Vec<EntryState>>,
    /// The IDs as a person reads them, without the difference between `A` and `a`.
    read: BTreeSet<String>,
}

/// The change that a command made, as the body of its event.
pub type RegisterEvent = CValue;

fn params<'a>(value: &'a CValue, known: &[&str]) -> Result<&'a Fields> {
    let CValue::Obj(fields) = value else { return Err(RegisterError::BadParams("an object is expected")) };
    if fields.keys().any(|k| !known.contains(&k.as_str())) {
        return Err(RegisterError::BadParams("unknown parameter"));
    }
    Ok(fields)
}

fn required<'a>(fields: &'a Fields, key: &'static str) -> Result<&'a str> {
    get(fields, key).ok_or(RegisterError::BadParams(key))
}

fn date<'a>(fields: &'a Fields, key: &'static str) -> Result<Option<&'a str>> {
    match fields.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) if is_date(s) => Ok(Some(s)),
        Some(_) => Err(RegisterError::BadParams(key)),
    }
}

fn check_id(id: &str) -> Result<()> {
    let plain = !id.is_empty() && id.len() <= MAX_ID_BYTES && id.trim() == id && !id.chars().any(is_forbidden_char);
    if plain && !id.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(RegisterError::BadParams("id"))
    }
}

/// The fields that a command or a list can give.
pub const FIELDS: [&str; 13] = [
    "id",
    "kind",
    "name",
    "make",
    "model",
    "serial",
    "resolution",
    "range",
    "instrument_model",
    "calibrated_on",
    "cal_due",
    "certificate",
    "certificate_digest",
];

/// Where a list of entries comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin<'a> {
    /// In the words of the user.
    pub name: &'a str,
    pub digest: Digest,
    /// The date of the list, `YYYY-MM-DD`.
    pub taken_on: &'a str,
    /// Whether the list may bring back a calibration that was corrected.
    pub replace_corrections: bool,
}

/// What became of one entry of a list.
#[derive(Debug, Clone, PartialEq)]
pub enum Taken {
    Added(RegisterEvent),
    /// The list has a newer calibration.
    Updated(RegisterEvent),
    /// The register has the entry already, with this calibration, a newer one, or retired. `differs` if the
    /// list says something else about it.
    Kept {
        differs: bool,
    },
    /// The list still has a calibration that a person has corrected in the register. Nothing is changed.
    Corrected,
}

impl InstrumentRegister {
    /// Takes over one entry of a list, given like the parameters of [`ADD_INSTRUMENT`]. The register then has
    /// the change already.
    pub fn take_over(&mut self, value: &CValue, from: &Origin<'_>, env: &RegisterEnv<'_>) -> Result<Taken> {
        if from.name.trim().is_empty() {
            return Err(RegisterError::BadParams("origin"));
        }
        if from.name.len() > MAX_TEXT_BYTES {
            return Err(RegisterError::TextTooLong("origin"));
        }
        if !is_date(from.taken_on) {
            return Err(RegisterError::BadParams("taken_on"));
        }
        let given = params(value, &[&FIELDS[..], &["effective"]].concat())?;
        let origin = |register: &mut Self, event: RegisterEvent, command: &str| -> Result<RegisterEvent> {
            let CValue::Obj(e) = &event else { return Err(RegisterError::StoreInvalid("event")) };
            let (Some(CValue::Obj(state)), Some(id), Some(on)) = (e.get("state"), get(e, "id"), get(e, "effective"))
            else {
                return Err(RegisterError::StoreInvalid("event"));
            };
            let mut state = state.clone();
            for (key, v) in ORIGIN.into_iter().zip([from.name, from.digest.as_str(), from.taken_on]) {
                state.insert(key.into(), text(v));
            }
            let event = Self::event(id, on, state, None, env)?;
            register.restore(command, &event)?;
            Ok(event)
        };
        let id = required(given, "id")?;
        let Ok(last) = self.latest(id) else {
            return Ok(Taken::Added({
                let event = self.add(value, env)?;
                origin(self, event, ADD_INSTRUMENT)?
            }));
        };
        let newer = date(given, "calibrated_on")?.is_some_and(|on| get(&last.fields, "calibrated_on") < Some(on));
        let was_corrected = !last.is_retired() && self.repeats_mistake(id, last, given, newer)?;
        if was_corrected && !from.replace_corrections {
            Self::fill(&mut Fields::from([("status".into(), text("active"))]), given, env)?;
            return Ok(Taken::Corrected);
        }
        // The newest calibration by date stands, whatever was corrected on the way to it.
        // A due date without that of its calibration does not say which one it is of.
        let last_due = last.calibration_due();
        let older = last.calibrated_on().is_some_and(|last| match get(given, "calibrated_on") {
            Some(on) => on < last,
            None => was_corrected && get(given, "cal_due").is_some_and(|due| last_due != Some(due)),
        });
        if last.is_retired() || older || !(newer || was_corrected) {
            // The row is read all the same: a shorter interval or a wrong line must not go by in silence.
            let mut row = Fields::from([("status".into(), text("active"))]);
            Self::fill(&mut row, given, env)?;
            let differs = last.is_retired() || row.iter().any(|(k, v)| last.fields.get(k) != Some(v));
            return Ok(Taken::Kept { differs });
        }
        // The entry can have a later state for another reason. Then the calibration counts from there on.
        let mut given = given.clone();
        if !given.contains_key("effective") {
            let on = get(&given, "calibrated_on").unwrap_or_default().max(last.effective.as_str());
            given.insert("effective".into(), text(on));
        }
        let event = self.update(&CValue::Obj(given), env)?;
        Ok(Taken::Updated(origin(self, event, UPDATE_INSTRUMENT)?))
    }

    /// Whether a row of a list says again what a person has corrected here. A correction counts as long as the
    /// calibration that it corrected is the last one; a newer calibration must not bring the mistake back either.
    fn repeats_mistake(&self, id: &str, last: &EntryState, given: &Fields, newer: bool) -> Result<bool> {
        let history = self.history(id)?;
        let on = |s: &EntryState| s.fields.get("calibrated_on").cloned();
        // 0.01mm and 0.010mm are one resolution.
        let number = |v: &CValue| match v {
            CValue::Str(s) => split(s).and_then(|(n, unit)| Some((Decimal::parse(n).ok()?, unit.to_owned()))),
            _ => None,
        };
        let same = |a: Option<&CValue>, b: &CValue| {
            a.is_some_and(|a| {
                a == b
                    || matches!((number(a), number(b)), (Some((m, u)), Some((n, v)))
                        if u == v && fid_num::kdec::cmp_dec(&m, &n).is_eq())
            })
        };
        // A retirement that was taken back says nothing against the calibration before it.
        Ok(history.iter().filter(|s| s.corrected && !s.is_retired()).any(|mistake| {
            let mut corrections = history.iter().filter(|s| s.corrects == Some(mistake.digest));
            corrections.any(|right| {
                (newer || on(right) == on(last))
                    && given.iter().any(|(key, said)| {
                        same(mistake.fields.get(key), said)
                            && !same(right.fields.get(key), said)
                            && !same(last.fields.get(key), said)
                    })
            })
        }))
    }

    fn history(&self, id: &str) -> Result<&[EntryState]> {
        self.entries.get(id).map(Vec::as_slice).ok_or_else(|| RegisterError::EntryNotFound(id.to_owned()))
    }

    /// The state of `id` that is in force on `date`, retired entries included. `None` if the register does not
    /// know the entry on that date.
    pub fn at(&self, id: &str, date: &str) -> Option<&EntryState> {
        let valid = self.entries.get(id)?.iter().filter(|s| !s.corrected && s.effective.as_str() <= date);
        valid.max_by_key(|s| s.place)
    }

    /// Runs one of the five commands. A write returns the event that has to be journaled; the register then
    /// has the change already.
    pub fn execute(
        &mut self,
        command: &str,
        value: &CValue,
        env: &RegisterEnv<'_>,
    ) -> Result<(CValue, Option<RegisterEvent>)> {
        let event = match command {
            ADD_INSTRUMENT => self.add(value, env)?,
            UPDATE_INSTRUMENT => self.update(value, env)?,
            RETIRE_INSTRUMENT => self.retire(value, env)?,
            LIST_INSTRUMENT => return Ok((self.list(value)?, None)),
            SHOW_INSTRUMENT => return Ok((self.show(value)?, None)),
            _ => return Err(RegisterError::BadParams("unknown command")),
        };
        self.restore(command, &event)?;
        let CValue::Obj(fields) = &event else { return Err(RegisterError::StoreInvalid("event")) };
        let of = |key: &str| (key.to_owned(), fields.get(key).cloned().unwrap_or(CValue::Null));
        let mut result: Fields = ["id", "effective", "digest"].map(of).into();
        if let (Some(CValue::Str(_)), Some(id)) = (fields.get("corrects"), get(fields, "id")) {
            let history = self.history(id)?;
            let place = history.last().map_or(0, |s| s.place);
            let later = history.iter().filter(|s| !s.corrected && s.place > place);
            result.insert("later".into(), CValue::Arr(later.map(|s| text(s.digest.as_str())).collect()));
        }
        Ok((CValue::Obj(result), Some(event)))
    }

    fn event(
        id: &str,
        effective: &str,
        fields: Fields,
        corrects: Option<Digest>,
        env: &RegisterEnv<'_>,
    ) -> Result<RegisterEvent> {
        let by = (env.by.0.to_owned(), env.by.1.to_owned());
        let state = EntryState::new(id, effective, by, fields, corrects)?;
        Ok(obj([
            ("corrects", corrects.map_or(CValue::Null, |d| text(d.as_str()))),
            ("id", text(id)),
            ("effective", text(effective)),
            ("by", principal(&state.by)),
            ("state", CValue::Obj(state.fields.clone())),
            ("digest", text(state.digest.as_str())),
        ]))
    }

    /// Put the given fields into `state` and check the whole.
    fn fill(state: &mut Fields, given: &Fields, env: &RegisterEnv<'_>) -> Result<()> {
        for key in TEXTS {
            if let Some(s) = get(given, key) {
                if s.len() > MAX_TEXT_BYTES {
                    return Err(RegisterError::TextTooLong(key));
                }
                state.insert(key.into(), text(s));
            }
        }
        if let Some(kind) = get(given, "kind") {
            if !KINDS.contains(&kind) {
                return Err(RegisterError::BadParams("kind"));
            }
            state.insert("kind".into(), text(kind));
        }
        for key in ["resolution", "range"] {
            if let Some(s) = get(given, key) {
                state.insert(key.into(), text(s));
            }
        }
        if let Some(model) = get(given, "instrument_model") {
            let digest = (env.models)(model).ok_or_else(|| RegisterError::ProfileNotFound(model.to_owned()))?;
            state.insert("instrument_model".into(), text(model));
            state.insert("profile".into(), text(digest.as_str()));
        }
        // A new calibration takes the due date and the certificate of the old one with it.
        let new = date(given, "calibrated_on")?;
        if let Some(on) = new {
            for key in ["cal_due", "certificate", "certificate_digest"] {
                if !given.contains_key(key) {
                    state.remove(key);
                }
            }
            state.insert("calibrated_on".into(), text(on));
        }
        if let Some(due) = date(given, "cal_due")? {
            state.insert("cal_due".into(), text(due));
        }
        if let Some(digest) = get(given, "certificate_digest") {
            let digest = Digest::parse(digest).map_err(|_| RegisterError::BadParams("certificate_digest"))?;
            state.insert("certificate_digest".into(), text(digest.as_str()));
        }
        if let (Some(on), Some(due)) = (get(state, "calibrated_on"), get(state, "cal_due")) {
            if due < on {
                return Err(RegisterError::BadParams("cal_due is before calibrated_on"));
            }
        }
        let resolution = get(state, "resolution").ok_or(RegisterError::BadParams("resolution"))?;
        let (kind, negative, num, _) = env.exact(resolution).ok_or(RegisterError::InvalidResolution)?;
        // A check of a gauge can use no coarser one.
        let coarse = split(resolution).and_then(|(n, _)| Decimal::parse(n).ok()).is_none_or(|d| d.exp10() > 3);
        if negative || num == 0 || coarse {
            return Err(RegisterError::InvalidResolution);
        }
        match get(state, "range") {
            Some(range) => env.check_range(range, &kind),
            None => Ok(()),
        }
    }

    fn add(&self, value: &CValue, env: &RegisterEnv<'_>) -> Result<RegisterEvent> {
        let given = params(value, &[&FIELDS[..], &["effective"]].concat())?;
        let id = required(given, "id")?;
        check_id(id)?;
        // Two entries that a person reads as one would be mixed up on the shop floor.
        if self.read.contains(&id.to_lowercase()) {
            return Err(RegisterError::EntryExists(id.to_owned()));
        }
        required(given, "kind")?;
        let mut state = Fields::from([("status".into(), text("active"))]);
        Self::fill(&mut state, given, env)?;
        let effective = date(given, "effective")?.or(get(&state, "calibrated_on")).unwrap_or(ALWAYS).to_owned();
        Self::event(id, &effective, state, None, env)
    }

    /// The latest state of an entry that is no mistake.
    fn latest(&self, id: &str) -> Result<&EntryState> {
        let valid = self.history(id)?.iter().filter(|s| !s.corrected);
        valid.max_by_key(|s| s.place).ok_or(RegisterError::StoreInvalid("history"))
    }

    /// The latest state of an entry that can still be changed.
    fn open(&self, id: &str) -> Result<&EntryState> {
        let last = self.latest(id)?;
        if last.is_retired() {
            return Err(RegisterError::Retired(id.to_owned()));
        }
        Ok(last)
    }

    fn update(&self, value: &CValue, env: &RegisterEnv<'_>) -> Result<RegisterEvent> {
        let given = params(value, &[&FIELDS[..], &["effective", "corrects"]].concat())?;
        let id = required(given, "id")?;
        if let Some(wrong) = get(given, "corrects") {
            return self.correct(id, wrong, given, env);
        }
        let last = self.open(id)?;
        if given.keys().all(|k| matches!(k.as_str(), "id" | "effective")) {
            return Err(RegisterError::BadParams("nothing to change"));
        }
        let mut state = last.fields.clone();
        // What is changed here does not come from there.
        for key in ORIGIN {
            state.remove(key);
        }
        Self::fill(&mut state, given, env)?;
        let effective = date(given, "effective")?.or(date(given, "calibrated_on")?);
        let effective = effective.ok_or(RegisterError::BadParams("effective"))?;
        Self::check_start(&state, given, effective)?;
        Self::event(id, effective, state, None, env)
    }

    /// Before a new calibration, the one before it counts. A state that is in force earlier would hide it.
    fn check_start(state: &Fields, given: &Fields, effective: &str) -> Result<()> {
        let new = given.contains_key("calibrated_on");
        if new && get(state, "calibrated_on").is_some_and(|on| effective < on) {
            return Err(RegisterError::BadParams("effective is before the date of the new calibration"));
        }
        Ok(())
    }

    /// The uncorrected states directly before and after `place`.
    fn beside(&self, id: &str, place: usize) -> Result<[Option<&EntryState>; 2]> {
        let valid = || self.entries.get(id).into_iter().flatten().filter(|s| !s.corrected);
        self.history(id)?;
        Ok([
            valid().filter(|s| s.place < place).max_by_key(|s| s.place),
            valid().filter(|s| s.place > place).min_by_key(|s| s.place),
        ])
    }

    fn correct(&self, id: &str, wrong: &str, given: &Fields, env: &RegisterEnv<'_>) -> Result<RegisterEvent> {
        let wrong = Digest::parse(wrong).map_err(|_| RegisterError::BadParams("corrects"))?;
        let mistake = self.history(id)?.iter().find(|s| !s.corrected && s.digest == wrong);
        let mistake = mistake.ok_or(RegisterError::BadParams(
            "corrects is not the digest of a state of this entry that is still valid",
        ))?;
        if !given.contains_key("kind") || !given.contains_key("resolution") {
            return Err(RegisterError::BadParams(
                "a correction states the whole entry anew, as it was added, with kind and resolution",
            ));
        }
        let mut state = Fields::from([("status".into(), text("active"))]);
        Self::fill(&mut state, given, env)?;
        let before = self.beside(id, mistake.place)?[0];
        // Neither the day of the mistake nor that of the calibration is taken in silence: one of them could
        // hide the state before.
        let begin =
            date(given, "effective")?.ok_or_else(|| RegisterError::CorrectionWithoutDate(mistake.effective.clone()))?;
        if before.is_some() {
            Self::check_start(&state, given, begin)?;
        }
        if state == mistake.fields && begin == mistake.effective {
            return Err(RegisterError::BadParams("nothing to correct"));
        }
        Self::event(id, begin, state, Some(wrong), env)
    }

    fn retire(&self, value: &CValue, env: &RegisterEnv<'_>) -> Result<RegisterEvent> {
        let given = params(value, &["id", "effective", "reason"])?;
        let id = required(given, "id")?;
        let mut state = self.open(id)?.fields.clone();
        let reason = required(given, "reason")?;
        if reason.trim().is_empty() {
            return Err(RegisterError::BadParams("reason"));
        }
        if reason.len() > MAX_TEXT_BYTES {
            return Err(RegisterError::TextTooLong("reason"));
        }
        state.insert("status".into(), text("retired"));
        state.insert("reason".into(), text(reason));
        Self::event(id, date(given, "effective")?.ok_or(RegisterError::BadParams("effective"))?, state, None, env)
    }

    fn list(&self, value: &CValue) -> Result<CValue> {
        let given = params(value, &["kind", "status", "on_date"])?;
        let on = date(given, "on_date")?.ok_or(RegisterError::BadParams("on_date"))?;
        let wanted = |state: &EntryState, key: &str| {
            get(given, key).is_none_or(|wanted| get(&state.fields, key) == Some(wanted))
        };
        let mut rows = Vec::new();
        for (id, history) in &self.entries {
            // An entry that is not known yet on that day is listed with what it will be, and says so.
            let state = self.at(id, on);
            let Some(shown) = state.or(history.iter().filter(|s| !s.corrected).min_by_key(|s| s.place)) else {
                continue;
            };
            if !wanted(shown, "kind") || !wanted(shown, "status") {
                continue;
            }
            let calibration = state.map_or(CalibrationStatus::Unknown, |s| s.calibration(on));
            rows.push(obj([
                ("id", text(id)),
                ("known", CValue::Bool(state.is_some())),
                ("calibration", text(calibration.as_str())),
                ("state", shown.to_value()),
            ]));
        }
        Ok(obj([("on_date", text(on)), ("instruments", CValue::Arr(rows))]))
    }

    fn show(&self, value: &CValue) -> Result<CValue> {
        let id = required(params(value, &["id"])?, "id")?;
        let history = self.history(id)?.iter().map(EntryState::to_value).collect();
        Ok(obj([("id", text(id)), ("history", CValue::Arr(history))]))
    }

    /// Takes over the event of an accepted change. Its digest must be that of its state, and it must follow
    /// from the events before.
    pub fn restore(&mut self, command: &str, event: &RegisterEvent) -> Result<()> {
        let bad = RegisterError::StoreInvalid;
        let CValue::Obj(e) = event else { return Err(bad("event")) };
        let (Some(id), Some(effective)) = (get(e, "id"), get(e, "effective")) else { return Err(bad("event")) };
        let (Some(CValue::Obj(by)), Some(CValue::Obj(fields))) = (e.get("by"), e.get("state")) else {
            return Err(bad("event"));
        };
        let (Some(kind), Some(name)) = (get(by, "kind"), get(by, "id")) else { return Err(bad("by")) };
        let corrects = match e.get("corrects") {
            None | Some(CValue::Null) => None,
            Some(CValue::Str(d)) => Some(Digest::parse(d).map_err(|_| bad("corrects"))?),
            Some(_) => return Err(bad("corrects")),
        };
        let mut state = EntryState::new(id, effective, (kind.to_owned(), name.to_owned()), fields.clone(), corrects)?;
        if get(e, "digest") != Some(state.digest.as_str()) || !is_date(effective) {
            return Err(bad("the state has another digest"));
        }
        if state.is_retired() != (command == RETIRE_INSTRUMENT) {
            return Err(bad("status"));
        }
        if command == ADD_INSTRUMENT {
            if self.entries.contains_key(id) {
                return Err(bad("the entry exists"));
            }
            self.read.insert(id.to_lowercase());
            self.entries.insert(id.to_owned(), vec![state]);
            return Ok(());
        }
        let place = match corrects {
            None => self.open(id)?.place + 1,
            Some(wrong) => {
                let mistake = self.history(id)?.iter().find(|s| !s.corrected && s.digest == wrong);
                mistake.filter(|_| command == UPDATE_INSTRUMENT).ok_or(bad("corrects"))?.place
            }
        };
        let [before, after] = self.beside(id, place)?;
        if let Some(before) = before.filter(|b| state.effective < b.effective) {
            return Err(RegisterError::EffectiveTooEarly(before.effective.clone()));
        }
        if let Some(after) = after.filter(|a| state.effective > a.effective) {
            return Err(RegisterError::EffectiveTooLate(after.effective.clone()));
        }
        state.place = place;
        let history = self.entries.entry(id.to_owned()).or_default();
        if let Some(mistake) = history.iter_mut().find(|s| !s.corrected && s.place == place) {
            mistake.corrected = true;
        }
        history.push(state);
        Ok(())
    }
}

/// The six definitions.
pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    let CValue::Arr(all) =
        fid_canon::parse(include_bytes!("register.json")).map_err(|_| DefError::Json("instrument register"))?
    else {
        return Err(DefError::Json("instrument register"));
    };
    all.into_iter().map(CommandDef::from_value).collect()
}
