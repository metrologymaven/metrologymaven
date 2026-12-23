//! The statement of a declaration, its event and the declarations of a branch.

use super::{token, UecError};
use crate::model_store::AuthorKind;
use crate::results::{Quantity, ResultFacts};
use fid_bus::unit::{normalise, AuthoredLiteral};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kci::kci::sha256_digest;
use fid_kunc::dist::UnitCode;
use fid_kunc::uec::{assign, AssignInput, Basis, ContributorSource, RecordFacts, RecordTable, SourceClaim};
use fid_kunc::{EvidenceClass, Expanded, Mark, Method, ModelRef, PrincipalKind, SourceKind, SourceRef, StatementParts};
use fid_kunc::{Provenance, Uec0Reason, UncertaintyStatement};
use fid_num::kdec::Decimal;
use fid_registry::QuantityCatalogue;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeMap;

/// Longest source text, in characters.
pub const MAX_SOURCE_CHARS: usize = 2000;
/// Largest event, in bytes. A control character of the source takes six.
pub const MAX_EVENT_BYTES: usize = 32 * 1024;
const MAX_EVENT_DEPTH: usize = 6;
/// The one input of a declaration, for the class assignment.
const INPUT: &str = "declared";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn digest_of(v: &CValue) -> Result<Digest, UecError> {
    Ok(sha256_digest(&to_canonical_bytes(v).map_err(|_| UecError::Internal("no canonical form"))?))
}

/// The values of a declaration as they were written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Authored {
    pub(super) characteristic: String,
    pub(super) u: String,
    pub(super) k: String,
    /// Nobody gave k: it is the usual 2.
    pub(super) k_assumed: bool,
    pub(super) unit: String,
    pub(super) coverage_p: Option<String>,
    pub(super) source: String,
}

impl Authored {
    /// The declared values: what the digest of the model reference is computed over.
    fn values(&self) -> CValue {
        let mut o = BTreeMap::from([
            ("U".to_owned(), text(&self.u)),
            ("characteristic".to_owned(), text(&self.characteristic)),
            ("k".to_owned(), text(&self.k)),
            ("unit".to_owned(), text(&self.unit)),
        ]);
        if let Some(p) = &self.coverage_p {
            o.insert("coverage_p".to_owned(), text(p));
        }
        if self.k_assumed {
            o.insert("k_assumed".to_owned(), CValue::Bool(true));
        }
        CValue::Obj(o)
    }
}

/// A decimal above zero, as binary64.
fn above_zero(s: &str, field: &'static str) -> Result<f64, UecError> {
    let bad = UecError::InvalidNumber { field };
    let d = Decimal::parse(s).map_err(|_| bad.clone())?;
    if d.is_negative() || d.is_zero() {
        return Err(bad);
    }
    d.to_f64().map_err(|_| bad)
}

/// The statement of a declaration. The checks run in this order: source text, `U`, `k`, the
/// coverage probability, unit.
pub(super) fn statement(
    a: &Authored,
    quantity: Option<Quantity>,
    catalogue: &dyn QuantityCatalogue,
    by: &str,
    kind: AuthorKind,
    supersedes: Option<Digest>,
) -> Result<UncertaintyStatement, UecError> {
    if a.source.chars().count() > MAX_SOURCE_CHARS {
        return Err(UecError::SourceTooLong);
    }
    above_zero(&a.u, "U")?;
    let k = above_zero(&a.k, "k")?;
    if let Some(p) = &a.coverage_p {
        if above_zero(p, "coverage_p")? >= 1.0 {
            return Err(UecError::InvalidNumber { field: "coverage_p" });
        }
    }
    let of_unit = Quantity::of_unit(&a.unit, catalogue).ok_or(UecError::UnitMismatch)?;
    if quantity.is_some_and(|q| q != of_unit) {
        return Err(UecError::UnitMismatch);
    }
    let literal = AuthoredLiteral::new(&a.u, &a.unit).map_err(|_| UecError::InvalidNumber { field: "U" })?;
    let value =
        normalise(&literal, of_unit.kind(), catalogue).map_err(|_| UecError::InvalidNumber { field: "U" })?.si();

    // The declaration is the source record itself: its text, bound to nothing but its digest.
    let source = digest_of(&obj([("source", text(&a.source))]))?;
    let record = RecordFacts::Source { kind: SourceKind::Declared, origin: None };
    let records = RecordTable::new(vec![(source, record)]).map_err(|_| UecError::Internal("record table"))?;
    let claim = SourceClaim { kind: SourceKind::Declared, origin: None, digest: source };
    let assigned = assign(
        &AssignInput {
            basis: Basis::Declared,
            contributor_sources: vec![ContributorSource { input_id: INPUT.to_owned(), source: Some(claim) }],
            validation_record: None,
            model_bound: false,
            instruments_bound: false,
        },
        &records,
    )
    .map_err(|_| UecError::Internal("class assignment"))?;

    let mut parts = StatementParts::new(assigned.class());
    parts.method = Some(Method::Declared);
    parts.unit = Some(of_unit.si().to_owned());
    parts.expanded = Some(Expanded { value, k });
    parts.model = Some(ModelRef {
        id: token("um:declared/", &a.characteristic),
        semver: "1.0.0".to_owned(),
        digest: digest_of(&a.values())?,
    });
    let short: String = source.as_str().chars().skip("sha256:".len()).take(16).collect();
    parts.sources =
        vec![SourceRef { kind: SourceKind::Declared, id: format!("decl:{short}"), digest: source, unverified: false }];
    parts.provenance = Provenance {
        rule_sets: Vec::new(),
        principal: Some(token("", by)),
        principal_kind: Some(match kind {
            AuthorKind::Human => PrincipalKind::Human,
            AuthorKind::Agent => PrincipalKind::Agent,
            AuthorKind::Script => PrincipalKind::Script,
        }),
        proposal: kind != AuthorKind::Human,
        adopted_by: None,
        supersedes,
    };
    // Only a value out of the range of the type is left to refuse here.
    assigned.statement(parts).map_err(|_| UecError::InvalidNumber { field: "U" })
}

/// One committed declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclareEvent {
    pub(super) authored: Authored,
    pub(super) statement: UncertaintyStatement,
    /// The author principal kind.
    pub author_kind: AuthorKind,
    /// The bus-derived principal identity.
    pub by: String,
    /// The branch.
    pub branch: String,
}

impl DeclareEvent {
    /// The characteristic.
    pub fn characteristic(&self) -> &str {
        &self.authored.characteristic
    }

    /// The JSON value.
    pub fn to_value(&self) -> Result<CValue, UecError> {
        let statement =
            fid_canon::parse(self.statement.canonical_json()).map_err(|_| UecError::Internal("statement JSON"))?;
        Ok(obj([
            ("author_kind", text(self.author_kind.as_str())),
            ("branch", text(&self.branch)),
            ("by", text(&self.by)),
            ("command", text(super::DECLARE_UNCERTAINTY)),
            ("declared", self.authored.values()),
            ("source", text(&self.authored.source)),
            ("statement", statement),
        ]))
    }

    /// Canonical JSON bytes, no trailing newline.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, UecError> {
        to_canonical_bytes(&self.to_value()?).map_err(|_| UecError::Internal("no canonical form"))
    }

    /// Reads recorded bytes; they must be the canonical form of a valid event.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<DeclareEvent, UecError> {
        let v =
            parse_with_limits(bytes, MAX_EVENT_BYTES, MAX_EVENT_DEPTH).map_err(|_| UecError::BadEvent("not JSON"))?;
        let CValue::Obj(o) = v else { return Err(UecError::BadEvent("not an object")) };
        let Some(CValue::Obj(d)) = o.get("declared") else { return Err(UecError::BadEvent("no declared values")) };
        let s = |m: &BTreeMap<String, CValue>, k: &str| match m.get(k) {
            Some(CValue::Str(s)) => Ok(s.clone()),
            _ => Err(UecError::BadEvent("missing or mistyped key")),
        };
        if s(&o, "command")? != super::DECLARE_UNCERTAINTY {
            return Err(UecError::BadEvent("unknown command"));
        }
        let authored = Authored {
            characteristic: s(d, "characteristic")?,
            u: s(d, "U")?,
            k: s(d, "k")?,
            k_assumed: d.contains_key("k_assumed"),
            unit: s(d, "unit")?,
            coverage_p: d.get("coverage_p").map(|_| s(d, "coverage_p")).transpose()?,
            source: s(&o, "source")?,
        };
        let statement = o.get("statement").ok_or(UecError::BadEvent("no statement"))?;
        let statement = to_canonical_bytes(statement).map_err(|_| UecError::BadEvent("statement"))?;
        let event = DeclareEvent {
            authored,
            statement: UncertaintyStatement::parse_canonical(&statement)
                .map_err(|_| UecError::BadEvent("statement"))?,
            author_kind: AuthorKind::parse(&s(&o, "author_kind")?).ok_or(UecError::BadEvent("bad author_kind"))?,
            by: s(&o, "by")?,
            branch: s(&o, "branch")?,
        };
        if event.to_canonical_bytes()? != bytes {
            return Err(UecError::BadEvent("not the canonical form of an event"));
        }
        Ok(event)
    }
}

/// The declaration in force for a characteristic.
#[derive(Debug, Clone, PartialEq)]
pub struct Declared {
    /// The statement.
    pub statement: UncertaintyStatement,
    /// What the author named as the source. Untrusted text.
    pub source: String,
    /// The coverage probability the author gave for `U`.
    pub coverage_p: Option<f64>,
    /// Nobody gave the coverage factor: it is the usual 2.
    pub k_assumed: bool,
}

/// The uncertainty of a result with what its author said beside the statement.
#[derive(Debug, Clone, PartialEq)]
pub struct InForce {
    /// The statement.
    pub statement: UncertaintyStatement,
    /// For a declaration, the coverage probability its author gave.
    pub coverage_p: Option<f64>,
    /// For a declaration, that nobody gave its coverage factor.
    pub k_assumed: bool,
    /// For a declaration, the calculated uncertainty that it goes before, one of a program that is not released (D-108).
    pub not_used: Option<UncertaintyStatement>,
    /// For a calculated uncertainty, the declaration that it goes before.
    pub declared_not_used: Option<UncertaintyStatement>,
    /// The largest of all others there were: every earlier declaration of the characteristic, everything that was
    /// attached to the result, and what the results file claims. The last one is not enough: a second small one after
    /// a small one would hide the large one before it.
    pub replaced: Option<UncertaintyStatement>,
    /// This or any other uncertainty of the result was calculated for a place of a scan. It stays one, whatever
    /// uncertainty is used (D-130).
    pub of_place: bool,
}

/// The standard uncertainty that a statement gives or that its `U` and `k` stand for.
fn standard(s: &UncertaintyStatement) -> Option<f64> {
    s.u_std().or_else(|| s.expanded().map(|e| e.value / e.k))
}

fn sampled(s: &UncertaintyStatement) -> bool {
    s.marks().contains(&Mark::SampledOnly)
}

/// The largest of `others` in the unit of `now`, without `now` itself and without `shown`, which stand beside it anyway.
/// Of equal ones it is the last.
fn largest<'a>(
    now: &UncertaintyStatement,
    shown: &[&Option<UncertaintyStatement>],
    others: impl Iterator<Item = &'a UncertaintyStatement>,
) -> Option<UncertaintyStatement> {
    let mut found: Option<(f64, &UncertaintyStatement)> = None;
    for other in others {
        let known = other == now || shown.iter().any(|s| s.as_ref() == Some(other));
        // Between two results that are both not evaluated there is nothing to compare.
        let same_unit = other.unit() == now.unit() || now.unit().is_none();
        if let Some(u) = standard(other).filter(|_| !known && same_unit) {
            if found.is_none_or(|(most, _)| u >= most) {
                found = Some((u, other));
            }
        }
    }
    found.map(|(_, s)| s.clone())
}

impl InForce {
    /// A statement beside `earlier`, the others of the same result or characteristic.
    pub(crate) fn attached(statement: UncertaintyStatement, earlier: &[UncertaintyStatement]) -> InForce {
        let replaced = largest(&statement, &[], earlier.iter());
        let of_place = earlier.iter().chain([&statement]).any(sampled);
        InForce {
            statement,
            coverage_p: None,
            k_assumed: false,
            not_used: None,
            declared_not_used: None,
            replaced,
            of_place,
        }
    }

    /// Whether this uncertainty is less than half of one that it goes before: more than a new evaluation usually
    /// changes. It says so and blocks nothing, whoever stated it (D-118 rule 1).
    pub fn much_smaller(&self) -> bool {
        let others = [&self.replaced, &self.not_used, &self.declared_not_used].into_iter().flatten();
        let mut others = others.filter(|o| o.unit() == self.statement.unit()).filter_map(standard);
        standard(&self.statement).is_some_and(|u| others.any(|other| 2.0 * u < other))
    }

    /// That it belongs to one place of one scan, the sentence for [`Self::much_smaller`], and one for a length that no machine measures that well.
    pub fn warnings(&self) -> Vec<String> {
        let smaller = self.much_smaller().then(|| MUCH_SMALLER_TEXT.to_owned());
        let expanded = self.statement.expanded().map(|e| e.value).or_else(|| self.statement.u_std().map(|u| 2.0 * u));
        let length = expanded.filter(|_| self.statement.unit() == Some(UnitCode::Metre.as_str()));
        let place = self.of_place.then(|| ONE_PLACE.to_owned());
        place.into_iter().chain(smaller).chain(length.and_then(|u| fid_kunc::plain::too_small(u, None))).collect()
    }
}

/// What [`InForce::warnings`] says of a place of a scan.
const ONE_PLACE: &str = "This result is of a place of a scan: its uncertainty is of one place of one scan with one alignment. After a new scan or a new alignment it is out of date: make a new model and evaluate it again.";
/// What [`InForce::warnings`] says.
const MUCH_SMALLER_TEXT: &str = "This uncertainty is less than half of another one of the same result, which is shown with who stated it. Look at why before you rely on it.";

/// The declarations of one branch, rebuilt from its committed events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Declarations {
    /// The last declaration.
    by_characteristic: BTreeMap<String, Declared>,
    /// Every declaration of a characteristic, the oldest first.
    history: BTreeMap<String, Vec<UncertaintyStatement>>,
    /// Every statement there was, also those that were superseded: a decision or a report names them.
    all: BTreeMap<Digest, UncertaintyStatement>,
}

impl Declarations {
    /// The declaration in force for `characteristic`: the last one, whoever made it (D-072).
    pub fn get(&self, characteristic: &str) -> Option<&Declared> {
        self.by_characteristic.get(characteristic)
    }

    /// Takes over a committed event. It must name the declaration it follows as superseded.
    pub fn restore(&mut self, event: &DeclareEvent) -> Result<(), UecError> {
        let before = self.get(event.characteristic()).map(|d| d.statement.digest());
        let supersedes = event.statement.provenance().supersedes;
        // Before D-072 the declaration of a script or an agent could stand beside that of a person. It then named none
        // as superseded, or the next one named an earlier one than the last.
        let beside = supersedes.is_none() && event.statement.provenance().proposal;
        let earlier = || {
            supersedes.is_some_and(|d| {
                self.history.get(event.characteristic()).is_some_and(|all| all.iter().any(|s| s.digest() == d))
            })
        };
        if supersedes != before && !beside && !earlier() {
            return Err(UecError::BadEvent("the superseded statement is no earlier one of the characteristic"));
        }
        let coverage_p = event.authored.coverage_p.as_deref().map(|p| above_zero(p, "coverage_p")).transpose()?;
        let declared = Declared {
            statement: event.statement.clone(),
            source: event.authored.source.clone(),
            coverage_p,
            k_assumed: event.authored.k_assumed,
        };
        self.all.insert(event.statement.digest(), event.statement.clone());
        self.history.entry(event.characteristic().to_owned()).or_default().push(event.statement.clone());
        self.by_characteristic.insert(event.characteristic().to_owned(), declared);
        Ok(())
    }

    /// What a new declaration for `characteristic` is beside the earlier ones, if no result can say more.
    pub(super) fn declared(&self, characteristic: &str, statement: UncertaintyStatement) -> InForce {
        let earlier = self.history.get(characteristic).map_or(&[][..], Vec::as_slice);
        InForce::attached(statement, earlier)
    }

    /// The statement of `result`: its own evaluated one, unless that is of a program that is not released and there is a
    /// declaration, else the declaration for its characteristic, else its own claimed one, else UEC-0 with the reason of
    /// the project. Who made it does not matter (D-072).
    pub fn statement_of(&self, result: &ResultFacts) -> Result<UncertaintyStatement, UecError> {
        self.in_force(result).map(|f| f.statement)
    }

    /// The uncertainty of `result`, by the same rule, with everything that a surface has to show beside it. This is the
    /// one place that says so: who takes the statement alone leaves out what it replaced.
    pub fn in_force(&self, result: &ResultFacts) -> Result<InForce, UecError> {
        // What a program that is not released calculated decides nothing, so it is no reason to pass over what somebody
        // states (D-108 rule 4). That it is of a place of a scan stays true whatever is stated beside it (D-130).
        let decides_nothing_yet = |s: &UncertaintyStatement| {
            s.marks().contains(&Mark::KernelUnreleased) && !s.marks().contains(&Mark::SampledOnly)
        };
        let evaluated =
            |s: &UncertaintyStatement| s.class() != EvidenceClass::Uec0 && !s.is_claimed() && !decides_nothing_yet(s);
        let declared = self.get(&result.characteristic.id);
        let own = result.statement.as_ref();
        let mut out = InForce {
            statement: match own {
                Some(own) => own.clone(),
                None => not_evaluated(result.missing)?,
            },
            coverage_p: None,
            k_assumed: false,
            not_used: None,
            declared_not_used: None,
            replaced: None,
            of_place: result.earlier.iter().chain(own).any(sampled),
        };
        if let Some(declared) = declared {
            if own.is_some_and(evaluated) {
                out.declared_not_used = Some(declared.statement.clone());
            } else {
                let calculated = own.filter(|s| s.class() != EvidenceClass::Uec0 && !s.is_claimed());
                out.not_used = calculated.cloned();
                (out.coverage_p, out.k_assumed) = (declared.coverage_p, declared.k_assumed);
                out.statement = declared.statement.clone();
            }
        }
        let declarations = self.history.get(&result.characteristic.id).into_iter().flatten();
        let others = declarations.chain(&result.earlier).chain(own);
        out.replaced = largest(&out.statement, &[&out.not_used, &out.declared_not_used], others);
        Ok(out)
    }

    /// The statement with this digest, if one was declared or it says that nothing was evaluated.
    pub fn by_digest(&self, digest: &Digest) -> Result<Option<UncertaintyStatement>, UecError> {
        if let Some(statement) = self.all.get(digest) {
            return Ok(Some(statement.clone()));
        }
        // A UEC-0 statement holds its reason and nothing else, so it is made again and never stored.
        for reason in [Uec0Reason::ModelMissing, Uec0Reason::InstrumentMissing, Uec0Reason::UMissing] {
            let statement = not_evaluated(reason)?;
            if statement.digest() == *digest {
                return Ok(Some(statement));
            }
        }
        Ok(None)
    }
}

pub(crate) fn not_evaluated(reason: Uec0Reason) -> Result<UncertaintyStatement, UecError> {
    let mut parts = StatementParts::new(EvidenceClass::Uec0);
    parts.uec0_reason = Some(reason);
    UncertaintyStatement::new(parts).map_err(|_| UecError::Internal("UEC-0 statement"))
}

/// Exact replay of recorded declarations from `start`: each statement is built again from the
/// authored values, and the event must come out byte for byte.
pub fn replay(
    start: &Declarations,
    catalogue: &dyn QuantityCatalogue,
    events: &[Vec<u8>],
) -> (ReplayOutcome, Declarations) {
    let mut state = start.clone();
    for bytes in events {
        let Ok(event) = DeclareEvent::from_canonical_bytes(bytes) else {
            return (ReplayOutcome::NotReplayable, state);
        };
        // Which one it can name is checked when it is taken over.
        let before = event.statement.provenance().supersedes;
        let again = statement(&event.authored, None, catalogue, &event.by, event.author_kind, before);
        if again.as_ref() != Ok(&event.statement) || state.restore(&event).is_err() {
            return (ReplayOutcome::Divergent, state);
        }
    }
    (ReplayOutcome::Identical, state)
}
