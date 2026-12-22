//! Comparison points on scan data (spec node `SCAN.CMP.CPT`): a place with a direction and
//! tolerances, kept as a characteristic of `GDT.CHAR`, whose evaluation makes one ResultRecord.
//!
//! # Points
//!
//! A point is an extension characteristic that `scan.cmp` owns; [`Point`] is its payload. There are
//! three kinds ([`Source`]): a place on the nominal surface, the trim or normal deviation of a
//! station of an edge comparison (`SCAN.EDGE.EDEV`), and the wall thickness at a point of a
//! thickness field (`SCAN.THK.TFIELD`).
//!
//! # Values
//!
//! For a place on the surface the actual surface is searched from the nominal point with the
//! deviation primitive of `SCAN.CMP.DEV`, the two surfaces exchanged
//! ([`fid_scan_cmd::Project::read_probes`]). It gives a vector; the value is its component along the
//! nominal direction or along the axis, positive where material lies outside the nominal. The other
//! two kinds copy the value that the comparison or the field holds, bit for bit.
//!
//! # Records and decisions
//!
//! The record goes through the builder of `GDT.CHAR.RECORD`. The operator chain is the one the
//! mapping table gives for the characteristic `deviation`, or `thickness` for a wall. This crate
//! decides nothing: the rule named on the point is run by `UNC.DEC` with the uncertainty statement the
//! caller has for the characteristic, or UEC-0 without one, which gives `NOT_DECIDABLE(u_missing)`. A
//! point without a match has no record; the report lists it as `NOT_DECIDABLE(no_match)`.
//!
//! # State
//!
//! [`State`] holds what the commands read and change. Every command journals one event, and
//! [`State::replay`] runs an event again and compares its bytes. The latest result of a point is also
//! kept in the scan project under the ID of its characteristic, where a label can read it.
mod against;
mod eval;
mod event;
mod point;
mod texts;

pub use point::{Along, Component, Point, Source};

use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{CharError, GdtState, PlanIndex};
use fid_gdt::chars::dprof::CharId;
use fid_gdt::chars::interp::RegisterView;
use fid_gdt::chars::record::{RecordError, ResultStore};
use fid_gdt::resolve::CommandError;
use fid_gps::dmt::DmtTable;
use fid_io_reg::Principal;
use fid_kunc::UncertaintyStatement;
use fid_project::ObservationSource;
use fid_registry::{CommandDef, DefError};
use fid_replay::ReplayOutcome;
use fid_scan_cmd::{parse_flags, Args, Project, Spec};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use std::fmt;

pub const CREATE: Spec = Spec {
    id: "compare.point_create",
    title: "Create a toleranced comparison point on a nominal",
    fields: &[
        ("plan?", "string"),
        ("nominal", "id"),
        ("position?", "numbers"),
        ("direction?", "numbers"),
        ("max_offset?", "number"),
        ("face?", "string"),
        ("uv?", "numbers"),
        ("type?", "normal|axis_x|axis_y|axis_z"),
        ("frame?", "id"),
        ("upper", "number"),
        ("lower", "number"),
        ("search_radius", "number"),
        ("max_angle?", "number"),
        ("decision_rule?", "string"),
        ("name?", "string"),
    ],
};
pub const EVALUATE: Spec = Spec {
    id: "compare.point_evaluate",
    title: "Evaluate comparison points into ResultRecords",
    fields: &[
        ("points", "ids"),
        ("actual?", "id"),
        ("alignment?", "alignment|active"),
        ("excluded?", "string"),
        ("exclusion_reason?", "string"),
        ("run?", "string"),
    ],
};
pub const EDGE_POINTS: Spec = Spec {
    id: "compare.edge_create_points",
    title: "Create comparison points at stations of an edge comparison",
    fields: &[
        ("plan?", "string"),
        ("edge_comparison", "id"),
        ("stations", "numbers"),
        ("component", "trim|normal"),
        ("upper", "number"),
        ("lower", "number"),
        ("decision_rule?", "string"),
    ],
};
pub const THICKNESS_POINTS: Spec = Spec {
    id: "compare.thickness_create_points",
    title: "Create comparison points at points of a thickness field",
    fields: &[
        ("plan?", "string"),
        ("field", "id"),
        ("at?", "numbers"),
        ("snap?", "number"),
        ("indices?", "numbers"),
        ("lower", "number"),
        ("upper", "number"),
        ("decision_rule?", "string"),
    ],
};
/// The plan of a point that names none.
pub const DEFAULT_PLAN: &str = "inspection";
const SPECS: [&Spec; 4] = [&CREATE, &EVALUATE, &EDGE_POINTS, &THICKNESS_POINTS];

/// The four commands.
pub fn specs() -> impl Iterator<Item = &'static Spec> {
    SPECS.into_iter()
}
/// The registry definitions of the four commands.
pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    let one = |s: &&Spec| {
        let mut def = s.definition()?;
        texts::describe(&mut def);
        Ok(def)
    };
    SPECS.iter().map(one).collect()
}

/// Why a command was refused; [`Error::code`] is stable.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The upper tolerance is not above the lower one (`scan.cmp.bad_tolerance`).
    BadTolerance,
    /// The direction is not a unit vector within 1e-12, or the face has none there
    /// (`scan.cmp.bad_direction`).
    BadDirection,
    /// A parameter is out of its domain (`scan.cmp.invalid_parameter`).
    Parameter(&'static str),
    /// The characteristic is not a comparison point (`scan.cmp.not_a_comparison_point`).
    NotAPoint(String),
    /// The comparison or field that the point reads is gone or has changed
    /// (`scan.cmp.stale_source`).
    Stale(String),
    /// The mapping table has no row for the characteristic (`chain_not_resolved`).
    NoChain(&'static str),
    Scan(fid_scan_cmd::Error),
    Char(CharError),
    Chain(CommandError),
    Record(RecordError),
    /// The decision rule could not be named or run; the code is `UNC.DEC`'s.
    Decision(String),
}

impl Error {
    pub fn code(&self) -> &str {
        match self {
            Error::BadTolerance => "scan.cmp.bad_tolerance",
            Error::BadDirection => "scan.cmp.bad_direction",
            Error::Parameter(_) => "scan.cmp.invalid_parameter",
            Error::NotAPoint(_) => "scan.cmp.not_a_comparison_point",
            Error::Stale(_) => "scan.cmp.stale_source",
            Error::NoChain(_) => "chain_not_resolved",
            Error::Scan(e) => e.code,
            Error::Char(e) => e.code(),
            Error::Chain(e) => e.code(),
            Error::Record(e) => e.code(),
            Error::Decision(_) => "scan.cmp.bad_decision_rule",
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            Error::Parameter(s) | Error::NoChain(s) => write!(f, ": {s}"),
            Error::NotAPoint(s) | Error::Stale(s) | Error::Decision(s) => write!(f, ": {s}"),
            Error::Scan(e) => write!(f, ": {}", e.detail),
            Error::Char(e) => write!(f, ": {e}"),
            Error::Chain(e) => write!(f, ": {e}"),
            Error::Record(e) => write!(f, ": {e}"),
            Error::BadTolerance | Error::BadDirection => Ok(()),
        }
    }
}
impl std::error::Error for Error {}
impl From<fid_scan_cmd::Error> for Error {
    fn from(e: fid_scan_cmd::Error) -> Self {
        Error::Scan(e)
    }
}
impl From<CharError> for Error {
    fn from(e: CharError) -> Self {
        Error::Char(e)
    }
}
impl From<RecordError> for Error {
    fn from(e: RecordError) -> Self {
        Error::Record(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

/// What the commands read and do not change.
pub struct Env<'a> {
    /// The loaded mapping table of `GDT.RES`.
    pub table: Option<&'a DmtTable>,
    /// The interpretation register.
    pub register: &'a RegisterView,
    /// Uncertainty statements by characteristic, from UNC. A characteristic without one is UEC-0.
    pub statements: &'a BTreeMap<CharId, UncertaintyStatement>,
    pub plans: &'a dyn PlanIndex,
    /// The alignment that places the scan on the nominal has a warning.
    pub alignment_in_doubt: bool,
}

/// Whether the program decides if a place of a scan conforms. While this is false every place is
/// `NOT_DECIDABLE` with reason `decision_not_released`, whatever was measured. This is the only switch: no
/// parameter, setting or environment variable changes it.
const DECISIONS_RELEASED: bool = false;

/// What the commands change.
#[derive(Clone)]
pub struct State {
    /// The scan project: clouds, meshes, CAD, comparisons and fields.
    pub project: Project,
    /// Characteristics, governing specs and defaults profiles.
    pub gdt: GdtState,
    pub results: ResultStore,
    /// The events, canonical bytes.
    pub journal: Vec<Vec<u8>>,
    /// Whether a place of a scan gets a decision at all ([`DECISIONS_RELEASED`]).
    pub(crate) decides: bool,
    /// The host keeps the work of agents apart, so all of this state is of one branch.
    one_branch: bool,
}

pub(crate) fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}
pub(crate) fn obj<const N: usize>(members: [(&str, CValue); N]) -> CValue {
    CValue::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
pub(crate) fn canonical(v: &CValue) -> Result<Vec<u8>> {
    to_canonical_bytes(v).map_err(|_| Error::Parameter("not_canonical"))
}
pub(crate) fn hash(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

impl State {
    pub fn new(project: Project, gdt: GdtState) -> State {
        let (results, journal) = (ResultStore::new(), Vec::new());
        State { project, gdt, results, journal, decides: DECISIONS_RELEASED, one_branch: false }
    }
    /// The state of a host that has branches of its own, such as a project on the bus. Points and results of an
    /// agent are kept here like those of a person; the events still name who asked.
    pub fn on_one_branch(project: Project, gdt: GdtState) -> State {
        State { one_branch: true, ..State::new(project, gdt) }
    }
    /// Whose branch holds what `who` makes.
    pub(crate) fn holder(&self, who: Principal) -> Principal {
        if self.one_branch {
            Principal::Human
        } else {
            who
        }
    }
    /// A state that decides although decisions are not released, for the tests of the rules behind them. No
    /// program may use it (`tests/released.rs`).
    #[doc(hidden)]
    pub fn with_unreleased_decisions(project: Project, gdt: GdtState) -> State {
        State { decides: true, ..State::new(project, gdt) }
    }

    /// `fid <group> <sub> <flags>`; the source gives the clock and random bits of new identities.
    pub fn invoke_cli(
        &mut self,
        env: &Env<'_>,
        source: &mut dyn ObservationSource,
        who: Principal,
        words: &[&str],
    ) -> Result<CValue> {
        let [group, sub, flags @ ..] = words else { return Err(Error::Parameter("command")) };
        let name = format!("{group}.{}", sub.replace('-', "_"));
        let spec = SPECS.into_iter().find(|s| s.id == name).ok_or(Error::Parameter("command"))?;
        self.execute(env, source, who, spec, parse_flags(spec, flags)?)
    }

    /// The MCP tool form with JSON parameters.
    pub fn invoke_mcp(
        &mut self,
        env: &Env<'_>,
        source: &mut dyn ObservationSource,
        who: Principal,
        tool: &str,
        raw: &[u8],
    ) -> Result<CValue> {
        let spec = SPECS.into_iter().find(|s| s.id.replace('.', "_") == tool).ok_or(Error::Parameter("command"))?;
        let params = fid_canon::parse_with_limits(raw, 65536, 6).map_err(|_| Error::Parameter("json"))?;
        self.execute(env, source, who, spec, params)
    }

    fn execute(
        &mut self,
        env: &Env<'_>,
        source: &mut dyn ObservationSource,
        who: Principal,
        spec: &'static Spec,
        params: CValue,
    ) -> Result<CValue> {
        let a = Args::new(spec, &params)?;
        if spec.id == EVALUATE.id {
            let done = eval::evaluate(self, env, who, &a)?;
            return self.commit_evaluation(who, &params, done);
        }
        let wanted = point::plan(&self.project, spec, &a)?;
        let mut next = self.clone();
        let created = event::create(&mut next.gdt, env, source, self.holder(who), &self.taken(), &wanted)?;
        next.journal.push(event::creation(spec, who, &params, &wanted, &created)?);
        *self = next;
        let made = created.iter().map(|c| text(c.characteristic().parts().id.as_str())).collect();
        let mut out = BTreeMap::from([("outputs".to_owned(), CValue::Arr(made))]);
        if let Some(offset) = wanted.offset {
            out.insert("offset".to_owned(), CValue::Num(offset));
        }
        Ok(CValue::Obj(out))
    }

    fn taken(&self) -> Vec<Uuid> {
        let chars = [fid_gdt::chars::dprof::Branch::Working, fid_gdt::chars::dprof::Branch::Agent]
            .into_iter()
            .flat_map(|b| self.gdt.characteristics(b).map(|(_, c)| c.identity().uuid()));
        chars.chain(self.project.elements.keys().copied()).collect()
    }

    fn commit_evaluation(&mut self, who: Principal, params: &CValue, done: eval::Evaluated) -> Result<CValue> {
        let bytes = event::evaluation(who, params, &done, self.decides)?;
        let entry = hash(&bytes);
        let mut records = Vec::new();
        for item in &done.items {
            if let Some(b) = &item.record {
                records.push(b.clone().journal_entry(entry).finish()?);
            }
        }
        let report = done.report(&records);
        let mut project = self.project.clone();
        // The project has no agent branch; an agent's results stay in its own records.
        if self.holder(who) == Principal::Human {
            let mut made = records.iter();
            for item in &done.items {
                let record = if item.record.is_some() { made.next() } else { None };
                project.set_point_result(item.element, item.latest(record))?;
            }
        }
        let mut results = self.results.clone();
        results.commit_all(self.holder(who), records)?;
        self.project = project;
        self.results = results;
        self.journal.push(bytes);
        Ok(report)
    }

    /// Runs a journalled event again with its recorded principal and identities. `IDENTICAL` when it
    /// gives the recorded bytes; the state is changed only then.
    pub fn replay(&mut self, env: &Env<'_>, recorded: &[u8]) -> ReplayOutcome {
        let Some(e) = event::Recorded::parse(recorded) else { return ReplayOutcome::NotReplayable };
        let Some(spec) = SPECS.into_iter().find(|s| format!("{}@1", s.id) == e.command) else {
            return ReplayOutcome::NotReplayable;
        };
        let mut next = self.clone();
        match (e.decides, spec.id == EVALUATE.id) {
            (None, false) => {}
            // A decision that this program would not give is none.
            (Some(decides), true) if self.decides || !decides => next.decides = decides,
            _ => return ReplayOutcome::NotReplayable,
        }
        let mut run = || -> Result<()> {
            let a = Args::new(spec, &e.params)?;
            if spec.id == EVALUATE.id {
                let done = eval::evaluate(&next, env, e.principal, &a)?;
                next.commit_evaluation(e.principal, &e.params, done)?;
            } else {
                let wanted = point::plan(&next.project, spec, &a)?;
                event::recreate(&mut next.gdt, self.holder(e.principal), &wanted, &e.created)?;
                next.journal.push(event::creation(spec, e.principal, &e.params, &wanted, &e.created)?);
            }
            Ok(())
        };
        if run().is_ok() && next.journal.last().map(Vec::as_slice) == Some(recorded) {
            next.decides = self.decides;
            *self = next;
            ReplayOutcome::Identical
        } else {
            ReplayOutcome::Divergent
        }
    }
}
