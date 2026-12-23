//! The rule set a project evaluates with, and how it is taken on
//! ([D-071](../../../decisions/D-071-shipped-draft-gdt-rules.md)).
//!
//! The program ships one operator table and one defaults profile that an agent wrote
//! (`dmt/drafts/`). A project does not use a draft that nobody accepted for it, so a new one has no
//! rules at all. [`SHOW_COMMAND`] lists the shipped draft with its digest. [`ADOPT_COMMAND`] accepts it
//! by that digest. A person, a script or an agent can do it (D-072), and every result says who did. Its
//! event holds the whole table and profile, so the project keeps the
//! rules it was evaluated with when a later version ships others.
//!
//! Adopting is not a sign-off. No register names these rows, so every result they give says
//! `interpretation: provisional`.

use crate::chars::dprof::profile::profile_from_value;
use crate::chars::dprof::store::parse_principal;
use crate::chars::dprof::{Branch, DprofState, KeyVocabulary, ProfileDoc, ProfileRef};
use crate::chars::interp::RegisterView;
use crate::dmt_flow::roster::Dialect;
use crate::dmt_flow::status::{JournalExtract, JOURNAL_SCHEMA, PROPOSE_COMMAND};
use fid_canon::CValue;
use fid_gps::dmt::DmtTable;
use fid_io_reg::Principal;
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

/// Command ID of the read of the shipped draft.
pub const SHOW_COMMAND: &str = "gdt.show_rules@1";
/// Command ID of the adoption, also its event type.
pub const ADOPT_COMMAND: &str = "gdt.adopt_rules@1";
/// Who accepted the rules of the project, in words.
pub const ACCEPTED_BY: &str = "rules_accepted_by";
/// Since when the commands of the rule set and the plan spec exist.
const LIFECYCLE_SINCE: &str = "2026-12-22";
/// The author named for the shipped rows: they were written by an agent and no person proposed them.
const DRAFT_AUTHOR: &str = "metrology-maven-draft-author";

const SHIPPED_TABLE: &str = include_str!("../../../dmt/drafts/asme-y14.5-2018.table.json");
const SHIPPED_PROFILE: &str = include_str!("../../../dmt/drafts/asme-y14.5-2018.profile.json");

/// Why a rule set command was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesError {
    /// The table or the profile cannot be read.
    Malformed { what: &'static str, detail: String },
    /// The digest given is not the one of the shipped table.
    DigestMismatch { shipped: Digest },
    /// The project already evaluates with these rules.
    AlreadyAdopted,
    /// The project has other rules under the same profile version.
    Conflict { detail: String },
    /// A recorded event that cannot be read.
    Event { reason: &'static str },
}

impl RulesError {
    /// The stable code.
    pub fn code(&self) -> &'static str {
        match self {
            RulesError::Malformed { .. } => "malformed_rules",
            RulesError::DigestMismatch { .. } => "rules_digest_mismatch",
            RulesError::AlreadyAdopted => "rules_already_adopted",
            RulesError::Conflict { .. } => "rules_conflict",
            RulesError::Event { .. } => "event_invalid",
        }
    }
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let c = self.code();
        match self {
            RulesError::Malformed { what, detail } => write!(f, "{c}{{{what}: {}}}", detail.escape_debug()),
            RulesError::DigestMismatch { shipped } => write!(f, "{c}{{shipped: {}}}", shipped.as_str()),
            RulesError::Conflict { detail } => write!(f, "{c}{{{}}}", detail.escape_debug()),
            RulesError::Event { reason } => write!(f, "{c}{{{reason}}}"),
            RulesError::AlreadyAdopted => f.write_str(c),
        }
    }
}

impl std::error::Error for RulesError {}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn strs<'a>(items: impl IntoIterator<Item = &'a str>) -> CValue {
    CValue::Arr(items.into_iter().map(text).collect())
}

/// An operator table with the defaults profile written for it.
#[derive(Debug, Clone)]
pub struct RuleSet {
    table: DmtTable,
    vocabulary: KeyVocabulary,
    profile: ProfileDoc,
    register: RegisterView,
}

impl RuleSet {
    /// The draft this program ships.
    pub fn shipped() -> Result<RuleSet, RulesError> {
        let read = |what, s: &str| {
            fid_canon::parse(s.as_bytes()).map_err(|e| RulesError::Malformed { what, detail: e.to_string() })
        };
        RuleSet::from_values(&read("table", SHIPPED_TABLE)?, &read("profile", SHIPPED_PROFILE)?, false)
    }

    /// Reads a table and its profile. `adopted` says whether the project accepted them; if not,
    /// every evaluation with them is refused (`rule_not_admitted`).
    fn from_values(table: &CValue, profile: &CValue, adopted: bool) -> Result<RuleSet, RulesError> {
        let bad = |what, detail: String| RulesError::Malformed { what, detail };
        let table = DmtTable::from_value(table).map_err(|e| bad("table", e.to_string()))?;
        let vocabulary =
            KeyVocabulary::from_dmt_table(&table, Dialect::Asme).map_err(|e| bad("table", e.to_string()))?;
        let profile = profile_from_value(profile, &vocabulary).map_err(|e| bad("profile", e.to_string()))?;
        let register = register(&table, adopted)?;
        Ok(RuleSet { table, vocabulary, profile, register })
    }

    /// The operator table.
    pub fn table(&self) -> &DmtTable {
        &self.table
    }
    /// The keys a profile for this table may hold.
    pub fn vocabulary(&self) -> &KeyVocabulary {
        &self.vocabulary
    }
    /// The defaults profile.
    pub fn profile(&self) -> &ProfileDoc {
        &self.profile
    }
    /// What an evaluation reads the rows' status from: no signed register, and whether the rows are a
    /// draft still.
    pub fn register(&self) -> &RegisterView {
        &self.register
    }

    /// The result of [`SHOW_COMMAND`]. `in_use` is the digest of the table the project adopted, and
    /// `by` who accepted it.
    pub fn to_value(&self, in_use: Option<Digest>, by: Option<&str>) -> CValue {
        let rows = self.table.rows().values().map(|row| {
            let clauses = row.clauses().iter().map(|c| {
                obj([
                    ("clause", text(c.clause())),
                    ("designator", text(c.designator())),
                    ("edition", text(c.edition())),
                ])
            });
            obj([
                ("clauses", CValue::Arr(clauses.collect())),
                ("default_variant", text(row.default_variant())),
                ("key", text(row.key().as_str())),
                ("limitations", strs(row.limitations().iter().map(String::as_str))),
                ("notes", text(row.notes())),
                ("variants", strs(row.variants().iter().map(|c| c.variant()))),
            ])
        });
        obj([
            (ACCEPTED_BY, by.map_or(CValue::Null, text)),
            ("adopted", CValue::Bool(in_use == Some(self.table.digest()))),
            ("defaults_profile", text(&self.profile.reference().to_string())),
            ("interpretation", text("provisional")),
            ("review", text("draft: written by an agent and reviewed by no expert")),
            ("rows", CValue::Arr(rows.collect())),
            ("rules_in_use", in_use.map_or(CValue::Null, |d| text(d.as_str()))),
            ("table_digest", text(self.table.digest().as_str())),
        ])
    }

    /// Puts the profile where the project's characteristics can select it, as an agent's profile
    /// that was adopted.
    pub fn install(&self, dprof: &mut DprofState) -> Result<(), RulesError> {
        let conflict = |e: crate::chars::dprof::DprofError| RulesError::Conflict { detail: e.to_string() };
        dprof.publish(self.profile.clone(), Principal::Agent, "shipped", false).map_err(conflict)?;
        dprof.adopt(&self.profile.reference()).map_err(conflict)
    }
}

/// The rows as proposals of the agent that wrote them, which are never evaluated, or none once the
/// project has accepted the rows. The journal of the project says who did.
fn register(table: &DmtTable, adopted: bool) -> Result<RegisterView, RulesError> {
    let mut entries = Vec::new();
    if !adopted {
        let (kind, id) = ("agent", DRAFT_AUTHOR);
        for row in table.rows().values() {
            let hash = fid_canon::digest_bytes(format!("{kind} {} {}", table.digest().as_str(), row.key()).as_bytes());
            entries.push(obj([
                ("command", text(PROPOSE_COMMAND)),
                ("hash", text(Digest::from_bytes(hash.0).as_str())),
                ("principal", obj([("id", text(id)), ("kind", text(kind))])),
                ("record", CValue::Obj(BTreeMap::new())),
                ("row", row.to_cvalue()),
                ("utc", text("2026-12-22T00:00:00Z")),
            ]));
        }
    }
    let bad = |detail: String| RulesError::Malformed { what: "proposals", detail };
    let doc = obj([("entries", CValue::Arr(entries)), ("schema", text(JOURNAL_SCHEMA))]);
    let bytes = fid_canon::to_canonical_bytes(&doc).map_err(|e| bad(e.to_string()))?;
    let journal = JournalExtract::load(&bytes).map_err(|e| bad(e.to_string()))?;
    Ok(RegisterView::none(&journal))
}

/// Checks an adoption and gives its event: `rules_digest_mismatch` when
/// `table_digest` is not the shipped table's, then `rules_already_adopted`.
pub fn adopt(principal: Principal, table_digest: &str, in_use: Option<Digest>) -> Result<CValue, RulesError> {
    let shipped = RuleSet::shipped()?;
    let digest = shipped.table.digest();
    if table_digest != digest.as_str() {
        return Err(RulesError::DigestMismatch { shipped: digest });
    }
    if in_use == Some(digest) {
        return Err(RulesError::AlreadyAdopted);
    }
    let profile = fid_canon::parse(shipped.profile.canonical())
        .map_err(|e| RulesError::Malformed { what: "profile", detail: e.to_string() })?;
    Ok(obj([
        ("branch", text(Branch::Working.as_str())),
        ("command", text(ADOPT_COMMAND)),
        ("defaults_profile", text(&shipped.profile.reference().to_string())),
        ("principal", text(principal.as_str())),
        ("profile", profile),
        ("table", shipped.table.to_cvalue()),
        ("table_digest", text(digest.as_str())),
    ]))
}

/// Reads the rule set back from an adoption event, with its digests checked.
pub fn adopted(event: &CValue) -> Result<RuleSet, RulesError> {
    let bad = |reason| RulesError::Event { reason };
    const FIELDS: [&str; 7] =
        ["branch", "command", "defaults_profile", "principal", "profile", "table", "table_digest"];
    let CValue::Obj(o) = event else { return Err(bad("wrong_type")) };
    if o.len() != FIELDS.len() || !FIELDS.iter().all(|k| o.contains_key(*k)) {
        return Err(bad("bad_keys"));
    }
    let get = |k: &str| match o.get(k) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(bad("wrong_type")),
    };
    if get("command")? != ADOPT_COMMAND {
        return Err(bad("unknown_command"));
    }
    if parse_principal(get("principal")?).is_none() || get("branch")? != Branch::Working.as_str() {
        return Err(bad("bad_principal"));
    }
    let (Some(table), Some(profile)) = (o.get("table"), o.get("profile")) else { return Err(bad("bad_keys")) };
    let set = RuleSet::from_values(table, profile, true)?;
    if set.table.digest().as_str() != get("table_digest")? {
        return Err(bad("table_digest_mismatch"));
    }
    if ProfileRef::parse(get("defaults_profile")?) != Some(set.profile.reference()) {
        return Err(bad("profile_digest_mismatch"));
    }
    Ok(set)
}

/// The schema of [`ACCEPTED_BY`]; `maybe` when a project can have no rules.
pub fn accepted_by_schema(maybe: bool) -> CValue {
    obj([
        ("description", text("Who accepted the evaluation rules for this project: a person, a script, or an assistant, by the name that it gives itself. It does not mean that anybody reviewed them.")),
        ("type", if maybe { strs(["string", "null"]) } else { text("string") }),
    ])
}

const DIGEST_PATTERN: &str = "^sha256:[0-9a-f]{64}$";

/// `gdt.show_rules@1` (R0) and `gdt.adopt_rules@1` (W2).
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let string = || obj([("type", text("string"))]);
    let flag = || obj([("type", text("boolean"))]);
    let digest = |d: &str| obj([("description", text(d)), ("pattern", text(DIGEST_PATTERN)), ("type", text("string"))]);
    let object = |required: &[&str], properties: CValue| {
        obj([
            ("additionalProperties", CValue::Bool(false)),
            ("properties", properties),
            ("required", strs(required.iter().copied())),
            ("type", text("object")),
        ])
    };
    let strings = || obj([("items", string()), ("type", text("array"))]);
    let clause = object(
        &["clause", "designator", "edition"],
        obj([("clause", string()), ("designator", string()), ("edition", string())]),
    );
    let row = object(
        &["clauses", "default_variant", "key", "limitations", "notes", "variants"],
        obj([
            ("clauses", obj([("items", clause), ("type", text("array"))])),
            ("default_variant", string()),
            ("key", string()),
            ("limitations", strings()),
            ("notes", string()),
            ("variants", strings()),
        ]),
    );
    let show = object(
        &[
            "adopted",
            "defaults_profile",
            "interpretation",
            "review",
            "rows",
            ACCEPTED_BY,
            "rules_in_use",
            "table_digest",
        ],
        obj([
            (ACCEPTED_BY, accepted_by_schema(true)),
            ("adopted", flag()),
            ("defaults_profile", string()),
            ("interpretation", string()),
            ("review", string()),
            ("rows", obj([("items", row), ("type", text("array"))])),
            ("rules_in_use", obj([("type", strs(["string", "null"]))])),
            ("table_digest", digest("Digest of the shipped table.")),
        ]),
    );
    let adopt = object(
        &["defaults_profile", "dry_run", "interpretation", ACCEPTED_BY, "table_digest"],
        obj([
            (ACCEPTED_BY, accepted_by_schema(false)),
            ("defaults_profile", string()),
            ("dry_run", flag()),
            ("interpretation", string()),
            ("table_digest", digest("Digest of the table now in use.")),
        ]),
    );
    let adopt_params =
        object(&["table_digest"], obj([("table_digest", digest("The digest that gdt.show_rules printed."))]));
    Ok(vec![
        definition(Shape {
            id: SHOW_COMMAND,
            title: "Show the GD&T rules",
            description: "Lists the draft evaluation rules this program ships, with their clause numbers and known limits, and says which rules the project uses.",
            params: object(&[], obj([])),
            result: show,
            class: "R0",
            also: &[],
        })?,
        definition(Shape {
            id: ADOPT_COMMAND,
            title: "Adopt the GD&T rules",
            description: "Takes the shipped draft rules into the project, so characteristics can be evaluated. The rules are a draft that no expert has reviewed: results stay labelled provisional and say who accepted the rules.",
            params: adopt_params,
            result: adopt,
            class: "W2",
            also: &[],
        })?,
    ])
}

/// The parts in which the plain definitions of this crate differ.
pub(crate) struct Shape {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub params: CValue,
    pub result: CValue,
    pub class: &'static str,
    /// The events that it can make besides the one of its own name.
    pub also: &'static [&'static str],
}

/// The registry definition of `s`: exact, no files, no network, on the CLI and MCP. A W2 command
/// has one effect, the event of its own name.
pub(crate) fn definition(s: Shape) -> Result<CommandDef, DefError> {
    let writes = s.class == "W2";
    CommandDef::from_value(obj([
        ("algorithms", CValue::Arr(Vec::new())),
        ("cli_bare", CValue::Bool(false)),
        ("description", text(s.description)),
        ("determinism", text("D0")),
        ("effects", if writes { strs(s.also.iter().copied().chain([s.id])) } else { CValue::Arr(Vec::new()) }),
        ("exposure", strs(["cli", "mcp"])),
        ("fs_effect", text("none")),
        ("human_only", CValue::Bool(false)),
        ("id", text(s.id.split('@').next().unwrap_or(s.id))),
        ("idempotency", text("none")),
        ("lifecycle", obj([("since", text(LIFECYCLE_SINCE)), ("state", text("active"))])),
        ("major", CValue::Num(1.0)),
        ("mcp_projection", text("exposed")),
        ("network", text("none")),
        ("params_schema", s.params),
        ("preconditions", CValue::Arr(Vec::new())),
        ("result_schema", s.result),
        ("side_effect", text(s.class)),
        ("title", text(s.title)),
        ("undo", text(if writes { "head_move" } else { "not_undoable" })),
        ("web", text("available")),
    ]))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_rules_load_and_say_they_are_a_draft() {
        let set = RuleSet::shipped().unwrap();
        assert!(!set.table().rows().is_empty());
        for row in set.table().rows().values() {
            assert!(!row.synthetic(), "{}", row.key());
            assert!(row.limitations().iter().any(|l| l == "agent_draft_unreviewed"), "{}", row.key());
        }
        assert_eq!(command_defs().unwrap().len(), 2);
    }

    /// Whoever takes the draft on has to name it, and the record says who did (D-072).
    #[test]
    fn everybody_can_adopt_the_rules_that_they_name() {
        let digest = RuleSet::shipped().unwrap().table().digest();
        let other = Digest::from_bytes([3; 32]);
        assert_eq!(adopt(Principal::Human, other.as_str(), None), Err(RulesError::DigestMismatch { shipped: digest }));
        assert_eq!(adopt(Principal::Human, digest.as_str(), Some(digest)), Err(RulesError::AlreadyAdopted));
        for who in [Principal::Human, Principal::Agent, Principal::Script] {
            let event = adopt(who, digest.as_str(), None).unwrap();
            let set = adopted(&event).unwrap();
            assert_eq!(set.table().digest(), digest);
            let mut dprof = DprofState::new();
            set.install(&mut dprof).unwrap();
            assert!(dprof.resolve(Branch::Working, &set.profile().reference()).unwrap().adopted());
            let CValue::Obj(mut o) = event else { panic!() };
            assert_eq!(o.get("principal"), Some(&text(who.as_str())));
            o.insert("principal".to_owned(), text("nobody"));
            assert!(matches!(adopted(&CValue::Obj(o)), Err(RulesError::Event { reason: "bad_principal" })));
        }
    }
}
