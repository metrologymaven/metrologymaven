//! Parameters and result of `report.propose_balloons@1`.

use super::error::ProposeError;
use super::zone::ZoneGrid;
use crate::balloon::auto_parse::{words, DrawingNote, ParsedCallout, Unit};
use crate::balloon::auto_text::{PageKind, SheetRect};
use crate::balloon::sheet::{BalloonId, DrawingRevId, SheetId, SheetPoint};
use crate::doc::model::obj;
use crate::doc::text::{Text, Untrusted};
use fid_canon::CValue;
use fid_gdt::chars::model::{CharacteristicInput, Wire};
use fid_gdt::chars::spec::types::{dialect_wire, parse_dialect_wire};
use fid_gdt::dmt_flow::roster::Dialect;
use std::collections::BTreeMap;

/// Most proposals of one command.
pub const MAX_PROPOSALS: usize = 2_000;
/// Most OCR candidates of one command.
pub const MAX_OCR_CANDIDATES: usize = 5_000;
/// Most bytes of text in the OCR candidates of one command.
pub const MAX_OCR_BYTES: usize = 1 << 20;
/// The sheet has no text, only an image, and the caller gave no OCR candidates for it.
pub const RASTER_NEEDS_OCR: &str = "report.raster_sheet_needs_ocr";

words!(
    /// Where the text of a proposal comes from.
    Origin {
        /// From the text of the PDF.
        VectorParse = "vector_parse",
        /// At least in part from a candidate that the caller gave.
        OcrCandidate = "ocr_candidate",
    }
);

words!(
    /// What a person should know about a proposal besides the reasons of its callout.
    Remark {
        /// A plain length is proposed as `Length`; it may be a width, a height or a distance.
        KindAssumed = "kind_assumed",
        /// The callout applies to several features (`4X`). One characteristic stands for all of them.
        SeveralFeatures = "several_features",
        /// Another text stands right next to the callout, or a part of its line could not be read. It may
        /// say something about the requirement, such as `BOTH SIDES`.
        TextNear = "text_near",
        /// The callout has no unit, and nobody stated one: it is from a note on the sheet.
        UnitFromSheet = "unit_from_sheet",
        /// Letters and digits read from an image may be wrong.
        OcrText = "ocr_text",
        /// A balloon of the register points at this callout already, for another of its requirements.
        BalloonAtSamePlace = "balloon_at_same_place",
        /// The balloon at this callout is from an earlier revision of the drawing, where the text was another one.
        /// Its characteristic is not this requirement.
        CalloutChanged = "callout_changed",
        /// The balloon covers something, because no free place was found near the callout.
        NoFreePlace = "no_free_place",
        /// No ready characteristic: the callout has the confidence `low`.
        Unclear = "unclear",
        /// No ready characteristic: numbers such as `.5` are usual in inches, but the unit is mm.
        UnitDoubtful = "unit_doubtful",
        /// No ready characteristic: OCR candidates with different texts lie on each other.
        OcrConflict = "ocr_conflict",
        /// No ready characteristic: the tolerance is not at the callout.
        MissingLimits = "missing_limits",
        /// No ready characteristic: a basic or reference dimension has no tolerance of its own.
        NotMeasured = "not_measured",
        /// No ready characteristic: balloons do not support this kind yet.
        KindNotSupported = "kind_not_supported",
        /// No ready characteristic: a part of the callout has no place in the characteristic.
        NotCarried = "not_carried",
        /// No ready characteristic: what the symbol means depends on the dialect.
        DialectNeeded = "dialect_needed",
    }
);

/// A text that an OCR or vision program read from a sheet. It is untrusted, like the drawing itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrCandidate {
    pub sheet: SheetId,
    pub text: Untrusted<Text>,
    pub bbox: SheetRect,
    /// Height of the letters in 0.01 mm.
    pub font_h_cmm: i64,
    /// Counter-clockwise angle of the baseline, 0 to 359999 millidegrees.
    pub angle_mdeg: i32,
}

/// Parameters of `report.propose_balloons@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposeBalloons {
    pub drawing_rev: DrawingRevId,
    /// All sheets if left out.
    pub sheets: Option<Vec<SheetId>>,
    /// The dialect the drawing is written in.
    pub dialect: Option<Dialect>,
    /// The unit of numbers without one: mm or in.
    pub default_unit: Option<Unit>,
    pub zone_grid: Option<ZoneGrid>,
    pub ocr_candidates: Vec<OcrCandidate>,
}

fn s(t: &str) -> CValue {
    CValue::Str(t.to_string())
}

fn opt(t: Option<&str>) -> CValue {
    t.map_or(CValue::Null, s)
}

fn list<T>(items: &[T], f: impl Fn(&T) -> CValue) -> CValue {
    CValue::Arr(items.iter().map(f).collect())
}

type Map = BTreeMap<String, CValue>;

fn map<'a>(v: &'a CValue, keys: &[&str], what: &'static str) -> Result<&'a Map, ProposeError> {
    match v {
        CValue::Obj(m) if m.keys().all(|k| keys.contains(&k.as_str())) => Ok(m),
        _ => Err(ProposeError::BadParams(what)),
    }
}

fn items<'a>(v: &'a CValue, what: &'static str) -> Result<&'a [CValue], ProposeError> {
    match v {
        CValue::Arr(a) => Ok(a),
        _ => Err(ProposeError::BadParams(what)),
    }
}

fn text<'a>(m: &'a Map, k: &str, what: &'static str) -> Result<Option<&'a str>, ProposeError> {
    match m.get(k) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(t)) => Ok(Some(t)),
        Some(_) => Err(ProposeError::BadParams(what)),
    }
}

fn sheet_id(v: &CValue) -> Result<SheetId, ProposeError> {
    let CValue::Str(t) = v else { return Err(ProposeError::BadParams("sheet")) };
    SheetId::parse(t).map_err(|_| ProposeError::BadParams("sheet"))
}

/// A whole number in its shortest decimal form.
fn whole<T: std::str::FromStr + ToString>(m: &Map, k: &str, what: &'static str) -> Result<T, ProposeError> {
    let t = text(m, k, what)?.ok_or(ProposeError::BadParams(what))?;
    t.parse::<T>().ok().filter(|n| n.to_string() == t).ok_or(ProposeError::BadParams(what))
}

impl OcrCandidate {
    fn to_value(&self) -> CValue {
        obj([
            ("angle_mdeg", s(&self.angle_mdeg.to_string())),
            ("bbox", self.bbox.to_value()),
            ("font_h_cmm", s(&self.font_h_cmm.to_string())),
            ("sheet", s(&self.sheet.to_string())),
            ("text", s(self.text.untrusted_value().as_str())),
        ])
    }

    fn from_value(v: &CValue) -> Result<OcrCandidate, ProposeError> {
        let bad = "ocr_candidates";
        let m = map(v, &["angle_mdeg", "bbox", "font_h_cmm", "sheet", "text"], bad)?;
        let bbox = m.get("bbox").and_then(|b| SheetRect::from_value(b).ok()).ok_or(ProposeError::BadParams(bad))?;
        let angle_mdeg = if m.contains_key("angle_mdeg") { whole(m, "angle_mdeg", bad)? } else { 0 };
        let font_h_cmm = whole(m, "font_h_cmm", bad)?;
        if !(0..360_000).contains(&angle_mdeg) || !(1..=100_000).contains(&font_h_cmm) {
            return Err(ProposeError::BadParams(bad));
        }
        let t = text(m, "text", bad)?.ok_or(ProposeError::BadParams(bad))?;
        let sheet = sheet_id(m.get("sheet").unwrap_or(&CValue::Null))?;
        Ok(OcrCandidate { sheet, text: Untrusted::text(t)?, bbox, font_h_cmm, angle_mdeg })
    }
}

const KEYS: [&str; 6] = ["default_unit", "dialect", "drawing_rev", "ocr_candidates", "sheets", "zone_grid"];

impl ProposeBalloons {
    /// The proposals for a whole drawing, with nothing stated.
    pub fn new(drawing_rev: DrawingRevId) -> ProposeBalloons {
        ProposeBalloons {
            drawing_rev,
            sheets: None,
            dialect: None,
            default_unit: None,
            zone_grid: None,
            ocr_candidates: Vec::new(),
        }
    }

    /// The machine form, with every member.
    pub fn to_value(&self) -> CValue {
        obj([
            ("default_unit", opt(self.default_unit.map(Unit::as_str))),
            ("dialect", opt(self.dialect.map(dialect_wire))),
            ("drawing_rev", s(&self.drawing_rev.to_string())),
            ("ocr_candidates", list(&self.ocr_candidates, OcrCandidate::to_value)),
            ("sheets", self.sheets.as_ref().map_or(CValue::Null, |v| list(v, |id| s(&id.to_string())))),
            ("zone_grid", self.zone_grid.map_or(CValue::Null, ZoneGrid::to_value)),
        ])
    }

    /// Reads the parameters; only `drawing_rev` has to be there.
    pub fn from_value(v: &CValue) -> Result<ProposeBalloons, ProposeError> {
        let m = map(v, &KEYS, "unknown parameter, or not an object")?;
        let rev = text(m, "drawing_rev", "drawing_rev")?.and_then(|t| DrawingRevId::parse(t).ok());
        let mut p = ProposeBalloons::new(rev.ok_or(ProposeError::BadParams("drawing_rev"))?);
        if let Some(v) = m.get("sheets").filter(|v| **v != CValue::Null) {
            p.sheets = Some(items(v, "sheets")?.iter().map(sheet_id).collect::<Result<_, _>>()?);
        }
        if let Some(t) = text(m, "dialect", "dialect")? {
            p.dialect = Some(parse_dialect_wire(t).ok_or(ProposeError::BadParams("dialect"))?);
        }
        if let Some(t) = text(m, "default_unit", "default_unit")? {
            let unit = [Unit::Mm, Unit::Inch].into_iter().find(|u| u.as_str() == t);
            p.default_unit = Some(unit.ok_or(ProposeError::BadParams("default_unit"))?);
        }
        if let Some(v) = m.get("zone_grid").filter(|v| **v != CValue::Null) {
            p.zone_grid = Some(ZoneGrid::from_value(v)?);
        }
        if let Some(v) = m.get("ocr_candidates") {
            let v = items(v, "ocr_candidates")?;
            if v.len() > MAX_OCR_CANDIDATES {
                return Err(ProposeError::LimitExceeded { limit: "ocr_candidates", max: MAX_OCR_CANDIDATES });
            }
            p.ocr_candidates = v.iter().map(OcrCandidate::from_value).collect::<Result<_, _>>()?;
            let bytes: usize = p.ocr_candidates.iter().map(|c| c.text.untrusted_value().as_str().len()).sum();
            if bytes > MAX_OCR_BYTES {
                return Err(ProposeError::LimitExceeded { limit: "ocr_bytes", max: MAX_OCR_BYTES });
            }
        }
        Ok(p)
    }
}

/// A numbered balloon with its requirement, for a person to accept, change or leave.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    /// Goes on after the highest number of the drawing revision.
    pub number: u32,
    pub sheet: SheetId,
    pub anchor: SheetPoint,
    pub label: SheetPoint,
    pub zone: Option<String>,
    pub origin: Origin,
    /// The callout as read: text, place, requirement, confidence and reasons.
    pub callout: ParsedCallout,
    /// Ready for `report.add_char_balloon@1`. If `None`, the remarks say why.
    pub characteristic: Option<CharacteristicInput>,
    /// Sorted.
    pub remarks: Vec<Remark>,
    /// The balloons that were on the callout when the list was made, in the order of their numbers.
    pub balloons: Vec<BalloonId>,
}

impl Proposal {
    /// The machine form.
    pub fn to_value(&self) -> CValue {
        obj([
            ("anchor", self.anchor.to_value()),
            ("balloons", list(&self.balloons, |b| s(&b.to_string()))),
            ("callout", self.callout.to_value()),
            ("characteristic", self.characteristic.as_ref().map_or(CValue::Null, Wire::to_value)),
            ("label", self.label.to_value()),
            ("number", s(&self.number.to_string())),
            ("origin", s(self.origin.as_str())),
            ("remarks", list(&self.remarks, |r| s(r.as_str()))),
            ("sheet", s(&self.sheet.to_string())),
            ("zone", opt(self.zone.as_deref())),
        ])
    }
}

/// What was found on one sheet and is not a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetSummary {
    pub sheet: SheetId,
    /// Width and height when the list was made, in 0.01 mm. `None` for a scan whose size is not stated.
    pub size: Option<(i64, i64)>,
    pub page_kind: PageKind,
    /// Every line that is not a callout. A person has to read those on units and general tolerances, and
    /// any other may hold a requirement that the parser does not know.
    pub notes: Vec<DrawingNote>,
    pub stated_unit: Option<Unit>,
    /// Number of callouts that have their balloons already.
    pub already_ballooned: u32,
    /// Number of texts outside the sheet. Nobody sees them, so they have no effect.
    pub off_sheet: u32,
    /// Number of OCR candidates that were left out, because they lie on a text of the PDF or repeat another
    /// candidate.
    pub repeated_candidates: u32,
    /// Codes such as [`RASTER_NEEDS_OCR`].
    pub diagnostics: Vec<&'static str>,
    /// What the file has that was not read, as `report.extract_drawing_text@1` says it.
    pub warnings: Vec<String>,
}

impl SheetSummary {
    fn to_value(&self) -> CValue {
        let n = |n: u32| s(&n.to_string());
        let cmm = |n: i64| s(&n.to_string());
        obj([
            ("already_ballooned", n(self.already_ballooned)),
            ("diagnostics", list(&self.diagnostics, |d| s(d))),
            ("notes", list(&self.notes, DrawingNote::to_value)),
            ("off_sheet", n(self.off_sheet)),
            ("page_kind", s(self.page_kind.as_str())),
            ("repeated_candidates", n(self.repeated_candidates)),
            ("sheet", s(&self.sheet.to_string())),
            ("size", self.size.map_or(CValue::Null, |(w, h)| obj([("height", cmm(h)), ("width", cmm(w))]))),
            ("stated_unit", opt(self.stated_unit.map(Unit::as_str))),
            ("warnings", list(&self.warnings, |w| s(w))),
        ])
    }
}

/// Result of `report.propose_balloons@1`.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposals {
    pub drawing_rev: DrawingRevId,
    pub dialect: Option<Dialect>,
    /// Ascending by number.
    pub proposals: Vec<Proposal>,
    /// In the order of the drawing.
    pub sheets: Vec<SheetSummary>,
}

impl Proposals {
    /// The machine form.
    pub fn to_value(&self) -> CValue {
        obj([
            ("dialect", opt(self.dialect.map(dialect_wire))),
            ("drawing_rev", s(&self.drawing_rev.to_string())),
            ("proposals", list(&self.proposals, Proposal::to_value)),
            ("sheets", list(&self.sheets, SheetSummary::to_value)),
        ])
    }
}
