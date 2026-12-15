//! Ballooning of a 2D PDF drawing, over the commands of `RPT.BALLOON.AUTO`:
//!
//! 1. [`Drawing::read`] imports the drawing, reads its text and proposes a balloon for each callout.
//!    It writes nothing.
//! 2. A person reads the list and says which proposals they accept ([`Accept`]), and of which list
//!    ([`Drawing::list_id`]).
//! 3. [`Drawing::balloon`] places these and writes the ballooned PDF and the Form 3 starter table. The drawing is
//!    read anew for this, so it refuses if what the person saw is not what would be written.
//!
//! The state is in memory only. Nothing accepts a proposal that the caller has not named: proposals are
//! guesses of a program about an untrusted document (CONSTITUTION C5, C6).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};

use fid_canon::CValue;
use fid_gdt::chars::cmds::{CreateEnv, GdtState};
use fid_gdt::chars::dprof::{Branch, DprofState};
use fid_gdt::chars::qpid::{CounterRng, QpidAssigner};
use fid_gdt::chars::spec::{PlanId, SpecState};
use fid_gdt::dmt_flow::roster::Dialect;
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_project::Uuid;
use fid_report::balloon::auto_export::{PackOptions, PackSources, Requirement};
use fid_report::balloon::auto_parse::{NoteTag, Reason, Unit};
use fid_report::balloon::auto_propose::{
    adopt, propose_balloons, Accepted, Adoption, Proposal, Proposals, ProposeBalloons, ProposeEnv, ProposeError,
    ProposeEvent, Remark, MAX_PROPOSALS,
};
use fid_report::balloon::char::CharBalloonEnv;
use fid_report::balloon::register::BalloonRegister;
use fid_report::balloon::sheet::{
    add_drawing_balloon, AddDrawingParams, DeterministicV7Gen, DrawingRevId, DrawingStore, ImportEnv,
    MemoryDrawingBlobs, RevisionId, SheetError,
};
use fid_report::fmt::Catalog;
use fid_report_out::balloon_pack::{prepare, BalloonPackError, BalloonPackResult, PackRequest};
use fid_report_out::ExportSink;

/// The sample drawing: an invented plate with 7 dimensions and 3 feature control frames.
pub const SAMPLE_DRAWING: &[u8] = include_bytes!("../../../fixtures/slice/sample-drawing.pdf");
/// The name that [`write_sample`] gives it.
pub const SAMPLE_NAME: &str = "sample-drawing.pdf";
/// Digits of [`Drawing::list_id`]. It tells lists apart that differ by mistake; nothing is protected by it.
const LIST_ID_DIGITS: usize = 16;
/// IDs stay in memory and reach no file, so a fixed time is enough for them.
const ID_TIME_MS: u64 = 1_765_600_000_000;
const PART: [u8; 16] = [0x01, 0x90, 0, 0, 0, 0x50, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 1];
const PLAN: &str = "slice";

/// Why a drawing was not ballooned. No finished file was written then, unless it says so.
#[derive(Debug)]
pub enum BalloonError {
    /// The request is wrong; what about it.
    Request(String),
    /// A file or folder that cannot be used; which, and why.
    File(String),
    Drawing(SheetError),
    Propose(ProposeError),
    Export(BalloonPackError),
    /// A fixed value of this program is refused. It is a defect if this happens.
    Internal(&'static str),
}

impl fmt::Display for BalloonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BalloonError::Request(m) | BalloonError::File(m) => f.write_str(m),
            BalloonError::Drawing(e) => write!(f, "the drawing cannot be read: {e}"),
            BalloonError::Propose(e) => e.fmt(f),
            BalloonError::Export(e) => e.fmt(f),
            BalloonError::Internal(m) => write!(f, "internal error: {m}"),
        }
    }
}

impl std::error::Error for BalloonError {}

/// The proposals that a person accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accept {
    /// Every one that has a ready characteristic.
    AllReady,
    /// Exactly these. One that is not ready is an error.
    Numbers(BTreeSet<u32>),
}

impl Accept {
    /// `all`, or numbers and ranges such as `1,3-5`.
    pub fn parse(s: &str) -> Option<Accept> {
        if s == "all" {
            return Some(Accept::AllReady);
        }
        let known = |n: &u32| *n > 0 && usize::try_from(*n).is_ok_and(|n| n <= MAX_PROPOSALS);
        let number = |s: &str| s.parse::<u32>().ok().filter(|n| known(n) && n.to_string() == s);
        let mut out = BTreeSet::new();
        for part in s.split(',') {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            let (first, last) = (number(first)?, number(last)?);
            if last < first {
                return None;
            }
            out.extend(first..=last);
        }
        Some(Accept::Numbers(out))
    }
}

/// An imported drawing with its proposals.
pub struct Drawing {
    drawings: DrawingStore,
    blobs: MemoryDrawingBlobs,
    ids: DeterministicV7Gen,
    rev: DrawingRevId,
    digest: String,
    list_id: String,
    event: ProposeEvent,
    proposals: Proposals,
}

fn root(id: &str) -> Result<RootId, BalloonError> {
    RootId::new(id).ok_or(BalloonError::Internal("root"))
}

impl Drawing {
    /// Imports the PDF `file` and makes the proposals. `dialect` is the standard the drawing follows and
    /// `unit` the one of numbers without a unit; what is not given here is not assumed, and the proposals
    /// that need it say so.
    pub fn read(file: &Path, dialect: Option<Dialect>, unit: Option<Unit>) -> Result<Drawing, BalloonError> {
        let name = file.file_name().and_then(|n| n.to_str());
        let name = name.ok_or_else(|| file_error(file, "not the name of a file"))?;
        std::fs::metadata(file).map_err(|e| file_error(file, e))?;
        let folder = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let mut roots = RootSet::new();
        roots.insert(root("drawings")?, RootAccess::Import, folder);

        let (mut drawings, mut blobs) = (DrawingStore::new(), MemoryDrawingBlobs::default());
        let mut ids = DeterministicV7Gen::new(ID_TIME_MS);
        let part_rev = RevisionId::new(Uuid::from_bytes(PART)).ok_or(BalloonError::Internal("part revision"))?;
        let mut env = ImportEnv { roots: &roots, principal: Principal::Agent, blobs: &mut blobs, ids: &mut ids };
        let params = AddDrawingParams {
            part_rev,
            file: format!("root://drawings/{name}"),
            // Nobody stated them. They are in none of the files.
            drawing_number: "not stated".into(),
            revision_label: "not stated".into(),
            title: None,
            dry_run: false,
        };
        let added = add_drawing_balloon(&mut drawings, &mut env, &params).map_err(BalloonError::Drawing)?;
        let rev = added.drawing_rev.id;

        let mut params = ProposeBalloons::new(rev);
        params.dialect = dialect;
        params.default_unit = unit;
        let env = ProposeEnv { drawings: &drawings, blobs: &blobs, register: &BalloonRegister::new() };
        let proposals = propose_balloons(&env, &params).map_err(BalloonError::Propose)?;
        let event = ProposeEvent::new(params, &proposals).map_err(BalloonError::Propose)?;
        let digest = added.drawing_rev.source_digest.as_str().to_owned();
        let mut drawing = Drawing { drawings, blobs, ids, rev, digest, list_id: String::new(), event, proposals };
        // The event holds the dialect, the unit and the digest of all proposals. The text holds each
        // requirement as the table will say it.
        let list = [
            ("drawing_digest", CValue::Str(drawing.digest.clone())),
            ("event", drawing.event.to_value()),
            ("text", CValue::Str(drawing.sheets())),
        ];
        let list = CValue::Obj(list.map(|(k, v)| (k.to_owned(), v)).into());
        let list_id = fid_canon::digest(&list).map_err(|_| BalloonError::Internal("list"))?.to_string();
        drawing.list_id = list_id.trim_start_matches("sha256:").chars().take(LIST_ID_DIGITS).collect();
        Ok(drawing)
    }

    pub const fn proposals(&self) -> &Proposals {
        &self.proposals
    }

    /// Digest of the file as it was read.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Names this list: another drawing, dialect or unit, or another text in the list, gives another one.
    pub fn list_id(&self) -> &str {
        &self.list_id
    }

    /// Places the balloons of the proposals that a person accepts, and writes `ballooned.pdf` and
    /// `form3-starter.csv` into the local folder `out`, which is created if it is missing. Files that are
    /// there already are not replaced. `list` is the [`Drawing::list_id`] of the list that the person read.
    pub fn balloon(&self, list: &str, accept: &Accept, out: &Path) -> Result<Ballooned, BalloonError> {
        if list != self.list_id {
            let m =
                "this is not the list that --list names: the drawing, --dialect, --unit or this program is not the \
                     same. Run it without --accept and read the new list";
            return Err(BalloonError::Request(m.into()));
        }
        let Some(dialect) = self.proposals.dialect else {
            let m = "state the standard of the drawing with --dialect asme or --dialect iso before you accept";
            return Err(BalloonError::Request(m.into()));
        };
        let accepted: Vec<Accepted> = match accept {
            Accept::AllReady => {
                let ready = self.proposals.proposals.iter().filter(|p| p.characteristic.is_some());
                ready.map(|p| Accepted::unchanged(p.number)).collect()
            }
            Accept::Numbers(numbers) => {
                for n in numbers {
                    if !self.proposals.proposals.iter().any(|p| p.number == *n) {
                        return Err(BalloonError::Request(format!("there is no proposal {n}")));
                    }
                }
                numbers.iter().copied().map(Accepted::unchanged).collect()
            }
        };
        if accepted.is_empty() {
            return Err(BalloonError::Request("no proposal is ready, so there is nothing to accept".into()));
        }

        let taken_in: BTreeSet<u32> = accepted.iter().map(|a| a.number).collect();

        let plan = PlanId::parse(PLAN).ok_or(BalloonError::Internal("plan"))?;
        let plans = BTreeSet::from([plan]);
        let mut gdt = GdtState::new(SpecState::new(), DprofState::new());
        let mut register = BalloonRegister::new();
        let (mut rng, mut ids) = (CounterRng::new(0, ID_TIME_MS), self.ids.clone());
        let taken: Vec<Uuid> = Vec::new();
        let mut env = CharBalloonEnv {
            gdt: CreateEnv { ids: &mut QpidAssigner::new(Uuid::NIL, &mut rng, &taken), plans: &plans },
            sheets: &self.drawings,
            balloon_ids: &mut ids,
        };
        let adoption = Adoption { plan: PLAN.into(), dialect: Some(dialect), accepted };
        // The person is the one who named the proposals on the command line.
        adopt(&mut gdt, &mut register, &mut env, Principal::Human, (&self.event, &self.proposals), adoption)
            .map_err(BalloonError::Propose)?;

        let is_new = !out.exists();
        std::fs::create_dir_all(out).map_err(|e| file_error(out, e))?;
        let exports = root("exports")?;
        let mut roots = RootSet::new();
        roots.insert(exports.clone(), RootAccess::Export, out);
        let local = BTreeSet::from([exports]);
        let request = PackRequest {
            options: PackOptions { drawing_rev: self.rev, outcome_marking: false, include_unmeasured: true },
            out_dir: "root://exports".into(),
            base: None,
        };
        let sources = PackSources {
            drawings: &self.drawings,
            blobs: &self.blobs,
            register: &register,
            characteristics: &gdt,
            branch: Branch::Working,
            results: &BTreeMap::new(),
            catalog: &Catalog::english(),
        };
        let prepared = prepare(&request, sources, &ExportSink::new(&roots, &local), Principal::Agent);
        let pack = prepared.and_then(|p| p.place()).map_err(|e| {
            if is_new {
                // Only an empty folder can be removed like this.
                let _ = std::fs::remove_dir(out);
            }
            BalloonError::Export(e)
        })?;
        let (accepted, left_out) = self.proposals.proposals.iter().cloned().partition(|p| taken_in.contains(&p.number));
        Ok(Ballooned { pack, accepted, left_out, folder: out.to_owned() })
    }

    /// The machine form.
    pub fn to_value(&self) -> CValue {
        let members = [
            ("drawing_digest", CValue::Str(self.digest.clone())),
            ("list_id", CValue::Str(self.list_id.clone())),
            ("proposals", self.proposals.to_value()),
        ];
        CValue::Obj(members.map(|(k, v)| (k.to_owned(), v)).into())
    }

    /// What was read on each sheet.
    fn sheets(&self) -> String {
        let p = &self.proposals;
        let mut out = String::new();
        let mut line = |s: String| {
            let _ = writeln!(out, "{s}");
        };
        line(format!("Drawing {}", self.digest));
        for (index, sheet) in p.sheets.iter().enumerate() {
            line(format!("\nSheet {}", index + 1));
            for d in &sheet.diagnostics {
                line(format!("  ! {d}"));
            }
            for w in &sheet.warnings {
                line(format!("  ! not read: {}", shown(w)));
            }
            if sheet.off_sheet > 0 {
                line(format!("  ! texts outside of the sheet, not listed here: {}", sheet.off_sheet));
            }
            for p in p.proposals.iter().filter(|p| p.sheet == sheet.sheet) {
                let zone = p.zone.as_deref().map(|z| format!(" zone {}", shown(z))).unwrap_or_default();
                line(format!("  {:>3}{zone}  {}", p.number, quoted(p)));
                line(read_as(p));
                let reasons = p.callout.reasons.iter().map(|r| r.as_str());
                let why: Vec<&str> = p.remarks.iter().map(|r| r.as_str()).chain(reasons).collect();
                if !why.is_empty() {
                    line(format!("       look at: {}", why.join(", ")));
                }
            }
            for (tag, title) in [
                (NoteTag::Units, "Units"),
                (NoteTag::GeneralTolerance, "General tolerances"),
                (NoteTag::NoteOnly, "Other texts, without a balloon"),
            ] {
                let mut notes = sheet.notes.iter().filter(|n| n.tag == tag).peekable();
                if notes.peek().is_some() {
                    line(format!("  {title}:"));
                }
                for n in notes {
                    line(format!("       \"{}\"", shown(n.raw_text.untrusted_value().as_str())));
                }
            }
        }
        out
    }

    /// Whether any proposal can be accepted as the drawing was read.
    pub fn can_accept(&self) -> bool {
        self.proposals.dialect.is_some() && self.ready() > 0
    }

    fn ready(&self) -> usize {
        self.proposals.proposals.iter().filter(|p| p.characteristic.is_some()).count()
    }

    /// The list for a person, who decides on nothing else. So every reading is shown as it would be in
    /// the table, and every text that is not a callout is shown too.
    pub fn listing(&self) -> String {
        let p = &self.proposals;
        let mut out = self.sheets();
        let mut line = |s: &str| {
            let _ = writeln!(out, "{s}");
        };
        line(&format!("\nList {}: {} proposals, {} ready.", self.list_id, p.proposals.len(), self.ready()));
        if p.proposals.iter().any(|p| p.callout.reasons.contains(&Reason::MissingUnit)) {
            line("Numbers without a unit: look up the unit on the drawing and state it with --unit.");
        }
        if p.dialect.is_none() {
            line("State the standard of the drawing with --dialect before you accept.");
        }
        out
    }
}

/// The text as drawn, and for how many features it stands.
fn quoted(p: &Proposal) -> String {
    let text = shown(p.callout.raw_text.untrusted_value().as_str());
    match p.callout.count {
        0 | 1 => format!("\"{text}\""),
        n => format!("\"{text}\" (one balloon for {n} features)"),
    }
}

/// How the program read it, as it is in the table.
fn read_as(p: &Proposal) -> String {
    let Some(c) = &p.characteristic else {
        return "       NOT READY: cannot be accepted here".to_owned();
    };
    let mut r = Requirement::of_input(c);
    if p.callout.count > 1 {
        // Adopting the proposal adds this to the characteristic.
        r.more.push(Requirement::features(&p.callout.count.to_string()));
    }
    format!("       read as: {}", reading(&r))
}

fn file_error(path: &Path, why: impl fmt::Display) -> BalloonError {
    BalloonError::File(format!("{}: {why}", shown(&path.display().to_string())))
}

/// What [`Drawing::balloon`] did.
#[derive(Debug)]
pub struct Ballooned {
    pub pack: BalloonPackResult,
    pub accepted: Vec<Proposal>,
    /// These are on the drawing but have no balloon and no row.
    pub left_out: Vec<Proposal>,
    /// Where the files are.
    pub folder: PathBuf,
}

impl Ballooned {
    /// The machine form.
    pub fn to_value(&self) -> CValue {
        let numbers = |p: &[Proposal]| CValue::Arr(p.iter().map(|p| CValue::Str(p.number.to_string())).collect());
        let members = [
            ("accepted", numbers(&self.accepted)),
            ("left_out", numbers(&self.left_out)),
            ("pack", self.pack.to_value()),
        ];
        CValue::Obj(members.map(|(k, v)| (k.to_owned(), v)).into())
    }

    /// For a person: what was accepted, and what is still to do.
    pub fn summary(&self) -> String {
        let mut out = format!("Balloons placed: {}\n", self.pack.balloon_count);
        for p in &self.accepted {
            let _ = writeln!(out, "  {:>3}  {}\n{}", p.number, quoted(p), read_as(p));
        }
        let mut part = |title: &str, of: Vec<&Proposal>| {
            if !of.is_empty() {
                let _ = writeln!(out, "{title}");
            }
            for p in of {
                let _ = writeln!(out, "  {:>3}  {}", p.number, quoted(p));
            }
        };
        part("LEFT OUT, without a balloon and without a row:", self.left_out.iter().collect());
        let several = self.accepted.iter().filter(|p| p.remarks.contains(&Remark::SeveralFeatures));
        part("The table has one row for several features:", several.collect());
        if !self.pack.over_edge.is_empty() {
            let cut: Vec<String> = self.pack.over_edge.iter().map(u32::to_string).collect();
            let _ = writeln!(out, "CUT OFF by the edge of the sheet: {}", cut.join(", "));
        }
        let _ = writeln!(
            out,
            "Wrote {} and {} into {}\nThe table has the requirements only; nothing has been measured.",
            self.pack.pdf.name.as_str(),
            self.pack.csv.name.as_str(),
            shown(&self.folder.display().to_string())
        );
        out
    }
}

/// The cells of the table in one line.
fn reading(r: &Requirement) -> String {
    let mut out = vec![r.kind.clone()];
    out.extend(r.nominal.clone());
    let limit = |l: &Option<String>| l.clone().unwrap_or_else(|| "none".into());
    if let Some(limits) = r.limits {
        out.push(format!("limits {} to {} ({limits})", limit(&r.lower), limit(&r.upper)));
    }
    out.extend(r.tolerance.as_ref().map(|t| format!("tolerance {t}")));
    out.extend(r.unit.clone());
    out.extend(r.more.iter().map(|m| format!("[{m}]")));
    shown(&out.join(" "))
}

/// A text from the drawing for a terminal: what is not a visible character is written as an escape.
fn shown(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' | '\'' => out.push(c),
            c => out.extend(c.escape_debug()),
        }
    }
    out
}

/// Writes the sample drawing into the folder `out` and returns its path. It is left there, so that both
/// can be compared. A file of this name with another content is not replaced.
pub fn write_sample(out: &Path) -> Result<PathBuf, BalloonError> {
    let path = out.join(SAMPLE_NAME);
    let error = |e: std::io::Error| file_error(&path, e);
    std::fs::create_dir_all(out).map_err(error)?;
    match std::fs::File::create_new(&path) {
        Ok(mut f) => std::io::Write::write_all(&mut f, SAMPLE_DRAWING).map_err(error)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if std::fs::read(&path).map_err(error)? != SAMPLE_DRAWING {
                return Err(file_error(&path, "there is another file of this name"));
            }
        }
        Err(e) => return Err(error(e)),
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_text_is_shown_without_effect() {
        let hostile = "\u{1b}[2J\u{202e}\u{9b}\r\n\"Ø ± ⌖\" 'x' \\";
        assert_eq!(super::shown(hostile), "\\u{1b}[2J\\u{202e}\\u{9b}\\r\\n\"Ø ± ⌖\" 'x' \\\\");
    }
}
