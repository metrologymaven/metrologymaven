//! The statement of a declaration, its event and the declarations of a branch.

use super::{token, UecError};
use crate::model_store::AuthorKind;
use crate::results::{Quantity, ResultFacts};
use fid_bus::unit::{normalise, AuthoredLiteral};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kci::kci::sha256_digest;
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
    /// For a declaration, the calculated uncertainty that it goes before: a proposal, or one of a program that is
    /// not released (D-108). For a declared proposal also one that the results file claims. Whoever shows the declared one
    /// has to show this one too, so that nobody picks the smaller of two without a word.
    pub not_used: Option<UncertaintyStatement>,
    /// What an agent or a script declared after that, which nobody answers for.
    pub proposed: Option<UncertaintyStatement>,
}

/// Whether nobody answers for `statement` yet.
pub(crate) fn is_open(statement: &UncertaintyStatement) -> bool {
    statement.provenance().proposal && statement.provenance().adopted_by.is_none()
}

/// The declarations of one branch, rebuilt from its committed events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Declarations {
    /// The last declaration that a person answers for, or the last one if there is none.
    by_characteristic: BTreeMap<String, Declared>,
    /// The last proposal since then.
    proposed: BTreeMap<String, UncertaintyStatement>,
    /// Every statement there was, also those that were superseded: a decision or a report names them.
    all: BTreeMap<Digest, UncertaintyStatement>,
}

impl Declarations {
    /// The last proposal for `characteristic` since a person declared something.
    pub fn proposed(&self, characteristic: &str) -> Option<&UncertaintyStatement> {
        self.proposed.get(characteristic)
    }

    /// Whether a declaration like `new` takes the place of the one in force: a proposal does not take that of one
    /// that a person answers for.
    pub(super) fn replaces(&self, characteristic: &str, open: bool) -> bool {
        !open || self.get(characteristic).is_none_or(|d| is_open(&d.statement))
    }

    /// The declaration in force for `characteristic`: a proposal only if no person has declared anything.
    pub fn get(&self, characteristic: &str) -> Option<&Declared> {
        self.by_characteristic.get(characteristic)
    }

    /// Takes over a committed event. It must name the declaration it follows as superseded.
    pub fn restore(&mut self, event: &DeclareEvent) -> Result<(), UecError> {
        let before = self.get(event.characteristic()).map(|d| d.statement.digest());
        let supersedes = event.statement.provenance().supersedes;
        let replaces = self.replaces(event.characteristic(), is_open(&event.statement));
        // Earlier versions let a proposal name the declaration of a person as superseded, and the next one name that
        // proposal. It is none the less.
        let proposed = self.proposed(event.characteristic()).map(|p| p.digest());
        if supersedes != before && supersedes != proposed && (replaces || supersedes.is_some()) {
            return Err(UecError::BadEvent("the superseded statement is not the one in force"));
        }
        if !replaces {
            self.all.insert(event.statement.digest(), event.statement.clone());
            self.proposed.insert(event.characteristic().to_owned(), event.statement.clone());
            return Ok(());
        }
        self.proposed.remove(event.characteristic());
        let coverage_p = event.authored.coverage_p.as_deref().map(|p| above_zero(p, "coverage_p")).transpose()?;
        let declared = Declared {
            statement: event.statement.clone(),
            source: event.authored.source.clone(),
            coverage_p,
            k_assumed: event.authored.k_assumed,
        };
        self.all.insert(event.statement.digest(), event.statement.clone());
        self.by_characteristic.insert(event.characteristic().to_owned(), declared);
        Ok(())
    }

    /// The statement of `result`: its own evaluated one, unless that is a proposal or of a program that is not
    /// released and a person declared another one, else the declaration for its characteristic, else its own claimed one, else UEC-0 with the reason of the project.
    pub fn statement_of(&self, result: &ResultFacts) -> Result<UncertaintyStatement, UecError> {
        self.in_force(result).map(|f| f.statement)
    }

    /// The uncertainty of `result`, by the same rule.
    pub fn in_force(&self, result: &ResultFacts) -> Result<InForce, UecError> {
        let plain = |s: &UncertaintyStatement| InForce {
            statement: s.clone(),
            coverage_p: None,
            k_assumed: false,
            not_used: None,
            proposed: self.proposed(&result.characteristic.id).cloned(),
        };
        // What a program that is not released calculated decides nothing, so it is no reason to pass over what a
        // person states (D-108 rule 4).
        let evaluated = |s: &UncertaintyStatement| {
            s.class() != EvidenceClass::Uec0 && !s.is_claimed() && !s.marks().contains(&Mark::KernelUnreleased)
        };
        // Nobody answers for a proposal yet, so it does not push aside what a person states.
        let declared = self.get(&result.characteristic.id);
        let stated = declared.is_some_and(|d| !is_open(&d.statement));
        if let Some(own) = result.statement.as_ref().filter(|s| evaluated(s) && !(stated && is_open(s))) {
            return Ok(plain(own));
        }
        // Nor does a declared proposal push aside what was calculated, whoever calculated it.
        let calculated = |s: &&UncertaintyStatement| s.class() != EvidenceClass::Uec0 && !s.is_claimed();
        if let (Some(own), Some(d), false) = (result.statement.as_ref().filter(calculated), declared, stated) {
            return Ok(InForce { proposed: Some(d.statement.clone()), ..plain(own) });
        }
        if let Some(declared) = declared {
            return Ok(InForce {
                statement: declared.statement.clone(),
                coverage_p: declared.coverage_p,
                k_assumed: declared.k_assumed,
                proposed: self.proposed(&result.characteristic.id).cloned(),
                // What a file claims is another statement of somebody. A person who declares one goes before it, but a
                // proposal must not hide it.
                not_used: result
                    .statement
                    .clone()
                    .filter(|s| s.class() != EvidenceClass::Uec0 && !(s.is_claimed() && stated)),
            });
        }
        if let Some(own) = &result.statement {
            return Ok(plain(own));
        }
        Ok(plain(&not_evaluated(result.missing)?))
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
