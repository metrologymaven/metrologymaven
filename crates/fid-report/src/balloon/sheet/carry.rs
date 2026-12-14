//! Carry balloons forward to a new drawing revision (`RPT.BALLOON.SHEET.CARRY`).
//!
//! `report.carry_drawing_balloon@1` copies the balloons of an earlier drawing revision onto a
//! later one: same number, characteristic, positions and zone, a new UUIDv7 ID, and the old ID
//! kept in the target revision's `carried_from` map.
//!
//! The register depends on this module, so balloons are reached through [`BalloonSink`] and
//! never through the register directly. The command is planned and checked in full first; only
//! then are the drawing store and the sink changed, by steps that cannot fail, so there is
//! nothing to roll back.
//!
//! One event is journaled and both projections read it. [`super::replay_exact`] re-checks what
//! the drawing store owns (revisions, sheets, the sheet map, the predecessor map); the
//! register's own replay re-derives the balloons from the source revision.

use super::command::UuidV7Gen;
use super::error::SheetError;
use super::event::{canonical_digest, DrawingEvent};
use super::model::{BalloonId, DrawingRevId, DrawingRevision, SheetId, SheetInfo, SheetPoint};
use super::store::DrawingStore;
use crate::doc::model::obj;
use crate::doc::text::{Text, Untrusted};
use fid_canon::CValue;
use fid_gdt::chars::dprof::CharId;
use fid_store::cas::BlobRef;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Command and event ID: carry balloons forward (`W2`).
pub const CARRY_DRAWING_BALLOON: &str = "report.carry_drawing_balloon@1";

/// One balloon as carry reads it from, and hands it to, the register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalloonView {
    pub id: BalloonId,
    pub number: u32,
    pub sheet: SheetId,
    pub characteristic: CharId,
    pub anchor: SheetPoint,
    pub label: SheetPoint,
    pub zone: Option<Untrusted<Text>>,
}

impl BalloonView {
    fn to_value(&self) -> CValue {
        obj([
            ("anchor", self.anchor.to_value()),
            ("characteristic", CValue::Str(self.characteristic.as_str().to_string())),
            ("id", CValue::Str(self.id.to_string())),
            ("label", self.label.to_value()),
            ("number", CValue::Str(self.number.to_string())),
            ("sheet", CValue::Str(self.sheet.to_string())),
            ("zone", self.zone.as_ref().map_or(CValue::Null, Untrusted::to_value)),
        ])
    }
}

/// SHA-256 of the canonical list of created balloons, so that replay compares numbers, links,
/// positions and zones and not only IDs.
pub(crate) fn balloons_digest(balloons: &[BalloonView]) -> Result<Digest, SheetError> {
    canonical_digest(&CValue::Arr(balloons.iter().map(BalloonView::to_value).collect()))
}

/// An error of the balloon register, passed through with its own code (`Design: Errors`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkError {
    pub code: &'static str,
    /// The register's full message, code included.
    pub message: String,
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SinkError {}

/// What carry needs from the balloon register (`Design: Trait`). The register implements it
/// ([`RegisterSink`]), so this module does not depend on the register.
///
/// [`RegisterSink`]: crate::balloon::register::RegisterSink
pub trait BalloonSink {
    /// The balloons on `rev`, in any order.
    fn list(&self, rev: DrawingRevId) -> Vec<BalloonView>;

    /// Checks that all of `balloons` can be added to `rev` together. Changes nothing.
    fn check_add(&self, sheets: &dyn SheetInfo, rev: DrawingRevId, balloons: &[BalloonView]) -> Result<(), SinkError>;

    /// Adds balloons that [`BalloonSink::check_add`] accepted, and records `event` as the one
    /// event that created them.
    fn commit_add(&mut self, balloons: Vec<BalloonView>, event: &CarryEvent);
}

/// Why a source balloon was not carried (`REQ-003`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotCarriedReason {
    /// Its sheet has no target sheet.
    NoMappedSheet,
    /// Its anchor or label lies outside the target sheet.
    OffSheet,
}

impl NotCarriedReason {
    /// Every reason, in wire order.
    pub const ALL: [NotCarriedReason; 2] = [NotCarriedReason::NoMappedSheet, NotCarriedReason::OffSheet];

    pub const fn as_str(self) -> &'static str {
        match self {
            NotCarriedReason::NoMappedSheet => "no_mapped_sheet",
            NotCarriedReason::OffSheet => "off_sheet",
        }
    }

    fn parse(s: &str) -> Option<NotCarriedReason> {
        NotCarriedReason::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

/// Parameters of `report.carry_drawing_balloon@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarryParams {
    pub from: DrawingRevId,
    pub to: DrawingRevId,
    /// `(source sheet, target sheet)` pairs; `None` pairs the sheets by index.
    pub sheet_map: Option<Vec<(SheetId, SheetId)>>,
    pub dry_run: bool,
}

impl CarryParams {
    /// `{from, to, sheet_map?: [{from, to}], dry_run?}`; unknown keys are `report.bad_params`.
    pub fn from_value(v: &CValue) -> Result<CarryParams, CarryError> {
        let CValue::Obj(m) = v else { return Err(CarryError::BadParams("params must be an object")) };
        if m.keys().any(|k| !["dry_run", "from", "sheet_map", "to"].contains(&k.as_str())) {
            return Err(CarryError::BadParams("unknown parameter"));
        }
        let rev = |k: &'static str| match m.get(k) {
            Some(CValue::Str(s)) => DrawingRevId::parse(s).map_err(|_| CarryError::BadParams(k)),
            _ => Err(CarryError::BadParams(k)),
        };
        Ok(CarryParams {
            from: rev("from")?,
            to: rev("to")?,
            sheet_map: match m.get("sheet_map") {
                None | Some(CValue::Null) => None,
                Some(v) => Some(read_pairs(v, SheetId::parse).ok_or(CarryError::BadParams("sheet_map"))?),
            },
            dry_run: match m.get("dry_run") {
                None => false,
                Some(CValue::Bool(b)) => *b,
                Some(_) => return Err(CarryError::BadParams("dry_run")),
            },
        })
    }
}

/// Result of `report.carry_drawing_balloon@1`; both lists ascend by source balloon number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarryResult {
    /// `(source balloon, new balloon)`. A dry run shows IDs that are not used afterwards.
    pub carried: Vec<(BalloonId, BalloonId)>,
    pub not_carried: Vec<(BalloonId, NotCarriedReason)>,
    /// False for a dry run.
    pub committed: bool,
}

impl CarryResult {
    pub fn to_value(&self) -> CValue {
        obj([
            ("carried", pairs_value(&self.carried)),
            ("committed", CValue::Bool(self.committed)),
            ("not_carried", not_carried_value(&self.not_carried)),
        ])
    }
}

/// A target sheet and the size, in 0.01 mm, that a carry checked positions against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetSheet {
    pub sheet: SheetId,
    pub width_cmm: i64,
    pub height_cmm: i64,
}

impl TargetSheet {
    fn to_value(self) -> CValue {
        obj([
            ("height_cmm", CValue::Str(self.height_cmm.to_string())),
            ("sheet", CValue::Str(self.sheet.to_string())),
            ("width_cmm", CValue::Str(self.width_cmm.to_string())),
        ])
    }

    fn from_value(v: &CValue) -> Option<TargetSheet> {
        let CValue::Obj(m) = v else { return None };
        let (3, Some(CValue::Str(sheet))) = (m.len(), m.get("sheet")) else { return None };
        // Only the form that `to_value` writes.
        let size = |k: &str| match m.get(k) {
            Some(CValue::Str(s)) => s.parse::<i64>().ok().filter(|n| *n > 0 && n.to_string() == *s),
            _ => None,
        };
        let (width_cmm, height_cmm) = (size("width_cmm")?, size("height_cmm")?);
        Some(TargetSheet { sheet: SheetId::parse(sheet).ok()?, width_cmm, height_cmm })
    }
}

/// The distinct target sheets of a map with their sizes. `None` if one is not ready.
fn target_sheets(sheet_map: &BTreeMap<SheetId, SheetId>, sheets: &dyn SheetInfo) -> Option<Vec<TargetSheet>> {
    let targets: BTreeSet<SheetId> = sheet_map.values().copied().collect();
    let sized =
        |sheet| sheets.bounds(sheet).map(|(width_cmm, height_cmm)| TargetSheet { sheet, width_cmm, height_cmm });
    targets.into_iter().map(sized).collect()
}

/// [`SheetInfo`] as it was when a carry ran: only its target sheets have a size.
pub(crate) struct SheetsAtCarry<'a> {
    now: &'a dyn SheetInfo,
    targets: BTreeMap<SheetId, (i64, i64)>,
}

impl<'a> SheetsAtCarry<'a> {
    pub(crate) fn new(now: &'a dyn SheetInfo, ev: &CarryEvent) -> SheetsAtCarry<'a> {
        let targets = ev.target_sheets.iter().map(|t| (t.sheet, (t.width_cmm, t.height_cmm))).collect();
        SheetsAtCarry { now, targets }
    }
}

impl SheetInfo for SheetsAtCarry<'_> {
    fn bounds(&self, s: SheetId) -> Option<(i64, i64)> {
        self.targets.get(&s).copied()
    }
    fn revision(&self, s: SheetId) -> Option<DrawingRevId> {
        self.now.revision(s)
    }
    fn image(&self, s: SheetId) -> Option<BlobRef> {
        self.now.image(s)
    }
    fn ready(&self, s: SheetId) -> bool {
        self.targets.contains_key(&s)
    }
}

/// The one journal event of a carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarryEvent {
    pub from: DrawingRevId,
    pub to: DrawingRevId,
    /// The sheet map that was used, ascending by source sheet ID, also when it was the default.
    pub sheet_map: Vec<(SheetId, SheetId)>,
    /// True when the caller gave no map and sheets were paired by index.
    pub default_map: bool,
    /// The mapped target sheets with the size they had, ascending by ID. The size of a raster
    /// sheet can be stated again later, and the register's replay needs the one of that time.
    pub target_sheets: Vec<TargetSheet>,
    pub carried: Vec<(BalloonId, BalloonId)>,
    pub not_carried: Vec<(BalloonId, NotCarriedReason)>,
    /// [`balloons_digest`] of the created balloons.
    pub balloons_digest: Digest,
    /// Digest of the command's canonical result.
    pub result_digest: Digest,
}

const EVENT_KEYS: [&str; 10] = [
    "balloons_digest",
    "carried",
    "default_map",
    "from",
    "kind",
    "not_carried",
    "result_digest",
    "sheet_map",
    "target_sheets",
    "to",
];

impl CarryEvent {
    pub fn to_value(&self) -> CValue {
        obj([
            ("balloons_digest", CValue::Str(self.balloons_digest.to_string())),
            ("carried", pairs_value(&self.carried)),
            ("default_map", CValue::Bool(self.default_map)),
            ("from", CValue::Str(self.from.to_string())),
            ("kind", CValue::Str(CARRY_DRAWING_BALLOON.to_string())),
            ("not_carried", not_carried_value(&self.not_carried)),
            ("result_digest", CValue::Str(self.result_digest.to_string())),
            ("sheet_map", pairs_value(&self.sheet_map)),
            ("target_sheets", CValue::Arr(self.target_sheets.iter().map(|t| t.to_value()).collect())),
            ("to", CValue::Str(self.to.to_string())),
        ])
    }

    /// Reads an event back; exactly the keys of [`CarryEvent::to_value`].
    pub fn from_value(v: &CValue) -> Result<CarryEvent, SheetError> {
        let bad = |what: &str| SheetError::Store(format!("carry event: {what}"));
        let CValue::Obj(m) = v else { return Err(bad("not an object")) };
        if m.len() != EVENT_KEYS.len() || EVENT_KEYS.iter().any(|k| !m.contains_key(*k)) {
            return Err(bad("keys"));
        }
        let text = |k: &str| match m.get(k) {
            Some(CValue::Str(s)) => Ok(s.as_str()),
            _ => Err(bad(k)),
        };
        if text("kind")? != CARRY_DRAWING_BALLOON {
            return Err(bad("kind"));
        }
        let list = |k: &str| m.get(k).ok_or_else(|| bad(k));
        let digest = |k: &str| Digest::parse(text(k)?).map_err(|_| bad(k));
        Ok(CarryEvent {
            from: DrawingRevId::parse(text("from")?).map_err(|_| bad("from"))?,
            to: DrawingRevId::parse(text("to")?).map_err(|_| bad("to"))?,
            sheet_map: read_pairs(list("sheet_map")?, SheetId::parse).ok_or_else(|| bad("sheet_map"))?,
            default_map: match list("default_map")? {
                CValue::Bool(b) => *b,
                _ => return Err(bad("default_map")),
            },
            target_sheets: match list("target_sheets")? {
                CValue::Arr(items) => items
                    .iter()
                    .map(TargetSheet::from_value)
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| bad("target_sheets"))?,
                _ => return Err(bad("target_sheets")),
            },
            carried: read_pairs(list("carried")?, BalloonId::parse).ok_or_else(|| bad("carried"))?,
            not_carried: read_not_carried(list("not_carried")?).ok_or_else(|| bad("not_carried"))?,
            balloons_digest: digest("balloons_digest")?,
            result_digest: digest("result_digest")?,
        })
    }

    fn result(&self) -> CarryResult {
        CarryResult { carried: self.carried.clone(), not_carried: self.not_carried.clone(), committed: true }
    }
}

/// Typed errors of `report.carry_drawing_balloon@1`. A failed command changes and journals
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarryError {
    /// `report.carry_target_invalid` (`REQ-004`).
    TargetInvalid { reason: &'static str },
    /// `report.not_found`: the source or target drawing revision does not exist.
    NotFound(&'static str),
    /// `report.bad_params`: malformed parameters or sheet map.
    BadParams(&'static str),
    /// The register refused a balloon; its own code.
    Sink(SinkError),
    /// `report.store_invalid`: an ID generator or canonicalisation fault.
    Store(String),
}

impl CarryError {
    /// Stable error code (CLI, MCP and tests).
    pub fn code(&self) -> &'static str {
        match self {
            CarryError::TargetInvalid { .. } => "report.carry_target_invalid",
            CarryError::NotFound(_) => "report.not_found",
            CarryError::BadParams(_) => "report.bad_params",
            CarryError::Sink(e) => e.code,
            CarryError::Store(_) => "report.store_invalid",
        }
    }
}

impl fmt::Display for CarryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CarryError::TargetInvalid { reason } => write!(f, "report.carry_target_invalid: {reason}"),
            CarryError::NotFound(what) => write!(f, "report.not_found: {what}"),
            CarryError::BadParams(why) => write!(f, "report.bad_params: {why}"),
            CarryError::Sink(e) => write!(f, "{e}"),
            CarryError::Store(detail) => write!(f, "report.store_invalid: {detail}"),
        }
    }
}

impl std::error::Error for CarryError {}

impl From<SheetError> for CarryError {
    fn from(e: SheetError) -> CarryError {
        CarryError::Store(e.to_string())
    }
}

/// `report.carry_drawing_balloon@1` (W2, one event; `REQ-001`..`REQ-005`).
///
/// Checks run in this order: both revisions exist, the target is valid (`REQ-004`), the sheet
/// map is well formed, and the register accepts every balloon.
pub fn carry_drawing_balloon(
    store: &mut DrawingStore,
    sink: &mut dyn BalloonSink,
    ids: &mut dyn UuidV7Gen,
    p: &CarryParams,
) -> Result<CarryResult, CarryError> {
    let (from, to) = check_revisions(store, p.from, p.to)?;
    if !sink.list(p.to).is_empty() {
        return Err(CarryError::TargetInvalid { reason: "target_has_balloons" });
    }
    let sheet_map = resolve_sheet_map(from, to, p.sheet_map.as_deref())?;
    let target_sheets =
        target_sheets(&sheet_map, store).ok_or(CarryError::TargetInvalid { reason: "sheet_not_ready" })?;
    let plan = plan_balloons(sink.list(p.from), &sheet_map, store)
        .ok_or(CarryError::TargetInvalid { reason: "sheet_not_ready" })?;

    let mut carried = Vec::with_capacity(plan.balloons.len());
    let mut balloons = plan.balloons;
    for b in &mut balloons {
        let new = BalloonId::new(ids.next_v7()?)
            .ok_or_else(|| CarryError::Store("id generator did not return a UUIDv7".to_string()))?;
        carried.push((b.id, new));
        b.id = new;
    }
    sink.check_add(store, p.to, &balloons).map_err(CarryError::Sink)?;

    let result = CarryResult { carried, not_carried: plan.not_carried, committed: !p.dry_run };
    if p.dry_run {
        return Ok(result);
    }
    let event = CarryEvent {
        from: p.from,
        to: p.to,
        sheet_map: sheet_map.into_iter().collect(),
        default_map: p.sheet_map.is_none(),
        target_sheets,
        carried: result.carried.clone(),
        not_carried: result.not_carried.clone(),
        balloons_digest: balloons_digest(&balloons)?,
        result_digest: canonical_digest(&result.to_value())?,
    };
    store.record_carry(&event)?;
    sink.commit_add(balloons, &event);
    Ok(result)
}

/// Wire form of [`carry_drawing_balloon`].
pub fn execute_carry(
    params: &CValue,
    store: &mut DrawingStore,
    sink: &mut dyn BalloonSink,
    ids: &mut dyn UuidV7Gen,
) -> Result<CValue, CarryError> {
    let p = CarryParams::from_value(params)?;
    carry_drawing_balloon(store, sink, ids, &p).map(|r| r.to_value())
}

/// Re-checks the drawing store's side of a carry event and applies it. False is a divergence.
pub(super) fn replay_carry(store: &mut DrawingStore, ev: &CarryEvent) -> bool {
    let Ok((from, to)) = check_revisions(store, ev.from, ev.to) else { return false };
    let requested = if ev.default_map { None } else { Some(ev.sheet_map.as_slice()) };
    let Ok(sheet_map) = resolve_sheet_map(from, to, requested) else { return false };
    if target_sheets(&sheet_map, store).as_ref() != Some(&ev.target_sheets) {
        return false;
    }
    if !sheet_map.into_iter().eq(ev.sheet_map.iter().copied()) {
        return false;
    }
    let new_ids: BTreeSet<BalloonId> = ev.carried.iter().map(|(_, new)| *new).collect();
    if new_ids.len() != ev.carried.len() || new_ids.iter().any(|id| store.is_carried(*id)) {
        return false;
    }
    if !canonical_digest(&ev.result().to_value()).is_ok_and(|d| d == ev.result_digest) {
        return false;
    }
    store.record_carry(ev).is_ok()
}

/// The balloons to create (still with their source IDs) and the ones left behind, both
/// ascending by source number.
pub(crate) struct CarryPlan {
    pub balloons: Vec<BalloonView>,
    pub not_carried: Vec<(BalloonId, NotCarriedReason)>,
}

/// Applies the sheet map and the target bounds to `source` (`REQ-003`). `None` when a mapped
/// target sheet has no bounds.
pub(crate) fn plan_balloons(
    mut source: Vec<BalloonView>,
    sheet_map: &BTreeMap<SheetId, SheetId>,
    sheets: &dyn SheetInfo,
) -> Option<CarryPlan> {
    source.sort_by_key(|b| (b.number, b.id));
    let mut plan = CarryPlan { balloons: Vec::with_capacity(source.len()), not_carried: Vec::new() };
    for mut b in source {
        let Some(&target) = sheet_map.get(&b.sheet) else {
            plan.not_carried.push((b.id, NotCarriedReason::NoMappedSheet));
            continue;
        };
        let (width, height) = sheets.bounds(target)?;
        if b.anchor.inside(width, height) && b.label.inside(width, height) {
            b.sheet = target;
            plan.balloons.push(b);
        } else {
            plan.not_carried.push((b.id, NotCarriedReason::OffSheet));
        }
    }
    Some(plan)
}

/// The two revisions, once the target is known to be another revision of the same part
/// revision with every sheet ready (`REQ-004`).
fn check_revisions(
    store: &DrawingStore,
    from: DrawingRevId,
    to: DrawingRevId,
) -> Result<(&DrawingRevision, &DrawingRevision), CarryError> {
    let from_rev = store.get_revision(from).ok_or(CarryError::NotFound("source drawing revision"))?;
    let to_rev = store.get_revision(to).ok_or(CarryError::NotFound("target drawing revision"))?;
    if from == to {
        return Err(CarryError::TargetInvalid { reason: "same_revision" });
    }
    if from_rev.part_rev != to_rev.part_rev {
        return Err(CarryError::TargetInvalid { reason: "different_part_revision" });
    }
    if to_rev.sheets.iter().any(|s| !store.ready(*s)) {
        return Err(CarryError::TargetInvalid { reason: "sheet_not_ready" });
    }
    Ok((from_rev, to_rev))
}

/// The requested map once checked, or the sheets paired by index. Several source sheets may go
/// to one target sheet; numbers stay unique, because they are unique on the source revision.
fn resolve_sheet_map(
    from: &DrawingRevision,
    to: &DrawingRevision,
    requested: Option<&[(SheetId, SheetId)]>,
) -> Result<BTreeMap<SheetId, SheetId>, CarryError> {
    let Some(pairs) = requested else {
        return Ok(from.sheets.iter().copied().zip(to.sheets.iter().copied()).collect());
    };
    let mut map = BTreeMap::new();
    for &(source, target) in pairs {
        if !from.sheets.contains(&source) {
            return Err(CarryError::BadParams("sheet_map names a sheet that is not on the source revision"));
        }
        if !to.sheets.contains(&target) {
            return Err(CarryError::BadParams("sheet_map names a sheet that is not on the target revision"));
        }
        if map.insert(source, target).is_some() {
            return Err(CarryError::BadParams("sheet_map names a source sheet twice"));
        }
    }
    Ok(map)
}

fn pairs_value<T: fmt::Display>(pairs: &[(T, T)]) -> CValue {
    CValue::Arr(
        pairs
            .iter()
            .map(|(from, to)| obj([("from", CValue::Str(from.to_string())), ("to", CValue::Str(to.to_string()))]))
            .collect(),
    )
}

fn read_pairs<T>(v: &CValue, parse: fn(&str) -> Result<T, SheetError>) -> Option<Vec<(T, T)>> {
    let CValue::Arr(items) = v else { return None };
    items
        .iter()
        .map(|item| {
            let (from, to) = two_strings(item, "from", "to")?;
            Some((parse(from).ok()?, parse(to).ok()?))
        })
        .collect()
}

fn not_carried_value(items: &[(BalloonId, NotCarriedReason)]) -> CValue {
    CValue::Arr(
        items
            .iter()
            .map(|(id, why)| {
                obj([("balloon", CValue::Str(id.to_string())), ("reason", CValue::Str(why.as_str().to_string()))])
            })
            .collect(),
    )
}

fn read_not_carried(v: &CValue) -> Option<Vec<(BalloonId, NotCarriedReason)>> {
    let CValue::Arr(items) = v else { return None };
    items
        .iter()
        .map(|item| {
            let (id, why) = two_strings(item, "balloon", "reason")?;
            Some((BalloonId::parse(id).ok()?, NotCarriedReason::parse(why)?))
        })
        .collect()
}

/// The two string members of an object that has exactly those two.
fn two_strings<'a>(v: &'a CValue, a: &str, b: &str) -> Option<(&'a str, &'a str)> {
    let CValue::Obj(m) = v else { return None };
    match (m.len(), m.get(a), m.get(b)) {
        (2, Some(CValue::Str(x)), Some(CValue::Str(y))) => Some((x, y)),
        _ => None,
    }
}

impl From<CarryEvent> for DrawingEvent {
    fn from(ev: CarryEvent) -> DrawingEvent {
        DrawingEvent::CarryDrawingBalloon(Box::new(ev))
    }
}
