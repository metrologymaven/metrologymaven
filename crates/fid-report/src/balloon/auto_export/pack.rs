//! The two parts of the pack, from the state of the journal head.

use super::draw::ballooned_pdf;
use super::require::{count_of, Requirement};
use crate::balloon::auto_propose::carried;
use crate::balloon::auto_text::AutoTextError;
use crate::balloon::block::{resolve, DrawingPayload, Sources};
use crate::balloon::register::{BalloonEvent, BalloonRegister};
use crate::balloon::sheet::{DrawingBlobBackend, DrawingRevId, DrawingSheet, DrawingStore, SheetError};
use crate::blocks::table::filter_outcome_of;
use crate::doc::ReportError;
use crate::fmt::{Catalog, OutcomeText, ValueText};
use crate::layout::frame::BlockFrame;
use crate::tmpl::slot::Outcome;
use fid_gdt::chars::cmds::GdtState;
use fid_gdt::chars::dprof::{Branch, CharId};
use fid_gdt::chars::spec::StdRef;
use fid_gdt::dmt_flow::roster::Dialect;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

/// Errors of the pack. [`PackError::code`] is stable.
#[derive(Debug, Clone, PartialEq)]
pub enum PackError {
    /// The drawing revision, one of its sheets, its file or a characteristic.
    NotFound(&'static str),
    /// The drawing revision has no balloon.
    NoBalloons,
    /// The drawing was imported as an image, so that there is no PDF to draw on.
    NotPdf,
    /// A balloon is not on its sheet.
    OutsideSheet {
        number: u32,
    },
    /// The drawing has another text at a balloon of an earlier revision than that revision.
    CalloutChanged {
        number: u32,
        note: String,
        /// How many more there are.
        more: usize,
    },
    Pdf(AutoTextError),
    Sheet(SheetError),
    Report(ReportError),
}

impl PackError {
    pub fn code(&self) -> &'static str {
        match self {
            PackError::NotFound(_) => "report.not_found",
            PackError::NoBalloons => "report.no_balloons",
            PackError::NotPdf => "report.drawing_not_pdf",
            PackError::OutsideSheet { .. } => "report.balloon_outside_sheet",
            PackError::CalloutChanged { .. } => "report.callout_changed",
            PackError::Pdf(e) => e.code(),
            PackError::Sheet(e) => e.code(),
            PackError::Report(e) => e.code(),
        }
    }
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackError::NotFound(what) => write!(f, "{}{{{what}}}", self.code()),
            PackError::OutsideSheet { number } => write!(f, "{}{{{number}}}", self.code()),
            PackError::CalloutChanged { number, note, more } => {
                write!(f, "{}{{{number}}}: balloon {number} is {note}", self.code())?;
                if *more > 0 {
                    write!(f, "; {more} more balloons are such")?;
                }
                f.write_str(
                    ". Make the characteristic that this drawing asks for and link the balloon to it, or remove the \
                     balloon and add one from the proposals for this drawing. If the callout has only moved, move the \
                     balloon to it",
                )
            }
            PackError::NoBalloons | PackError::NotPdf => f.write_str(self.code()),
            PackError::Pdf(e) => e.fmt(f),
            PackError::Sheet(e) => e.fmt(f),
            PackError::Report(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for PackError {}

/// The result of a characteristic, as the formatter wrote it.
#[derive(Debug, Clone, PartialEq)]
pub struct Form3Result {
    pub value: ValueText,
    pub outcome: OutcomeText,
}

/// One balloon of the drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct Form3Row {
    pub number: u32,
    /// Sheet of the drawing, from 1.
    pub sheet: u32,
    /// Untrusted text.
    pub zone: Option<String>,
    pub requirement: Requirement,
    /// The standards that govern it, e.g. `ASME Y14.5-2018`. Without one, the dialect that was stated with the
    /// callout.
    pub standards: Vec<String>,
    /// `None` if it has no result.
    pub result: Option<Form3Result>,
}

/// What the pack is made of.
#[derive(Clone, Copy)]
pub struct PackSources<'a> {
    pub drawings: &'a DrawingStore,
    pub blobs: &'a dyn DrawingBlobBackend,
    pub register: &'a BalloonRegister,
    pub characteristics: &'a GdtState,
    pub branch: Branch,
    /// The result to show for each characteristic that has one.
    pub results: &'a BTreeMap<CharId, Form3Result>,
    pub catalog: &'a Catalog,
}

/// What to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackOptions {
    pub drawing_rev: DrawingRevId,
    /// Mark each balloon with the decision on its characteristic.
    pub outcome_marking: bool,
    /// Give a row to characteristics without a result too.
    pub include_unmeasured: bool,
}

/// The ballooned PDF and the rows of Form 3, by balloon number.
#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    /// Digest of the drawing as imported.
    pub source: Digest,
    pub pdf: Vec<u8>,
    pub rows: Vec<Form3Row>,
    /// Balloons in the PDF.
    pub balloons: usize,
    /// Those that go over the edge of their sheet, by number.
    pub cut: Vec<u32>,
}

/// As standards are cited: `ASME Y14.5-2018`, `ISO 1101:2017`.
fn standard(s: &StdRef) -> String {
    let before_year = match s.body() {
        Dialect::Asme => '-',
        Dialect::Iso => ':',
    };
    format!("{} {}{before_year}{}", s.body().as_str().to_uppercase(), s.designator().to_uppercase(), s.edition())
}

/// Makes both parts. Nothing is written, and nothing is made if one of them cannot be made whole.
pub fn pack(from: PackSources<'_>, options: &PackOptions) -> Result<Pack, PackError> {
    let revision = from.drawings.get_revision(options.drawing_rev).ok_or(PackError::NotFound("drawing_rev"))?;
    // By number.
    let balloons = from.register.list(revision.id);
    if balloons.is_empty() {
        return Err(PackError::NoBalloons);
    }
    let sheet = |id| from.drawings.sheet(id).ok_or(PackError::NotFound("sheet"));
    let sheets = revision.sheets.iter().map(|id| sheet(*id)).collect::<Result<Vec<&DrawingSheet>, _>>()?;
    if sheets.iter().any(|s| s.image.is_some()) {
        return Err(PackError::NotPdf);
    }

    // What was stated with a callout, for a characteristic that no standard governs yet.
    let stated: BTreeMap<_, _> = from
        .register
        .journal()
        .iter()
        .filter_map(|e| match e {
            BalloonEvent::AddChar(e) => Some((&e.balloon.characteristic, e.dialect)),
            _ => None,
        })
        .collect();
    let taken = carried(from.drawings, from.blobs, from.register, revision.id);
    let mut changed = taken.iter().filter(|c| c.is_changed());
    if let Some(first) = changed.next() {
        return Err(PackError::CalloutChanged { number: first.number, note: first.note(), more: changed.count() });
    }
    let taken: BTreeMap<_, _> = taken.iter().map(|c| (c.balloon, c.note())).collect();
    let mut rows = Vec::new();
    for b in &balloons {
        let id = &b.characteristic;
        let stored = from.characteristics.get(from.branch, id).ok_or(PackError::NotFound("characteristic"))?;
        let result = from.results.get(id).cloned();
        if result.is_none() && !options.include_unmeasured {
            continue;
        }
        let spec = from.characteristics.specs.governing_spec(from.branch, id).flatten();
        let standards = spec.map_or(&[][..], |s| s.standards()).iter();
        let mut requirement = Requirement::of(stored.characteristic());
        requirement.more.extend(taken.get(&b.id).cloned());
        // One balloon for `2X` asks for two features, and it has one result.
        let features = count_of(stored.characteristic());
        if let (Some(n), Some(_)) = (features.filter(|n| *n > 1), &result) {
            requirement.more.push(format!("one result for {n} features: {} missing", n - 1));
        }
        rows.push(Form3Row {
            number: b.number,
            sheet: sheet(b.sheet)?.index.saturating_add(1),
            zone: b.zone.as_ref().map(|z| z.untrusted_value().as_str().to_string()),
            requirement,
            standards: match (standards.len(), stated.get(id)) {
                (0, Some(dialect)) => vec![format!("{} (edition not stated)", dialect.as_str().to_uppercase())],
                _ => standards.map(standard).collect(),
            },
            result,
        });
    }

    let outcome = |r: &Form3Result| r.outcome.outcome().map_or(Outcome::NotDecidable, filter_outcome_of);
    let outcomes = from.results.iter().map(|(id, r)| (id.clone(), outcome(r))).collect();
    let sources =
        Sources { register: from.register, sheets: from.drawings, outcomes: &outcomes, catalog: from.catalog };
    let (mut contents, mut drawn, mut cut) = (Vec::new(), 0, Vec::new());
    for s in sheets.into_iter().filter(|s| balloons.iter().any(|b| b.sheet == s.id)) {
        let payload = DrawingPayload {
            sheet: s.id,
            crop: None,
            scale: None,
            outcome_marking: options.outcome_marking,
            show_leaders: true,
        };
        // As large as the sheet, so that its coordinates stay as they are.
        let frame = BlockFrame { x: 0, y: 0, w: s.width_cmm, h: s.height_cmm };
        let content = resolve(&payload, &frame, sources).map_err(PackError::Report)?;
        if let Some((number, _)) = content.excluded.first() {
            return Err(PackError::OutsideSheet { number: *number });
        }
        drawn += content.glyphs.len();
        cut.extend(&content.cut);
        contents.push((s.index, content));
    }
    // A balloon on a sheet that is not of this revision. The register does not let that happen.
    if drawn != balloons.len() {
        return Err(PackError::NotFound("sheet"));
    }
    cut.sort_unstable();

    let source = from.blobs.get_blob(&revision.source_digest).map_err(PackError::Sheet)?;
    let source = source.ok_or(PackError::NotFound("source_blob"))?;
    let pdf = ballooned_pdf(&source, &contents).map_err(PackError::Pdf)?;
    Ok(Pack { source: revision.source_digest, pdf, rows, balloons: drawn, cut })
}
