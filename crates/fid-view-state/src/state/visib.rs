//! What is visible (spec leaf `VIZ.VIEW.VISIB.MODEL`): explicit rules, explorer filters and
//! layers of a [`ViewState`], and their evaluation against the entities of a document.
//!
//! # Queries
//!
//! An [`EntityQuery`] is one or more conditions joined by `and`. All of them must hold.
//!
//! ```text
//! type = mesh
//! status = NONCONFORMS, stale and name = Bore*
//! tag = datum and within = -0.1 -0.1 0 0.1 0.1 0.2
//! id = 018f0000-0000-7000-8000-000000000001
//! ```
//!
//! - `type`, `status`, `tag`, `name` and `id` take a list of values; one of them must match.
//!   A `type` also matches its subtypes: `feature` matches `feature.bore`.
//! - `status` is one of the display statuses the kernel supplies ([`STATUSES`]).
//! - `name` is a glob: `*` is any text, `?` one character. Letter case counts.
//! - `within` is a box, lower then upper corner in metres. The entity's bounds must lie in it.
//! - A value with a space, a comma or a quote is written in double quotes; `\` escapes `"` and `\`.
//!
//! The canonical text ([`EntityQuery::text`]) has one form for equal queries, so equal view states
//! have equal digests. A query names entities by what they are, never by render ID.

use super::{EntityId, ViewState};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The display statuses a filter can name.
pub const STATUSES: [&str; 6] = ["CONFORMS", "NONCONFORMS", "INDETERMINATE", "NOT_DECIDABLE", "not_evaluated", "stale"];
/// Most characters of a name pattern (REQ-VIZ.VIEW.VISIB.MODEL-004).
pub const MAX_PATTERN_CHARS: usize = 256;
/// Most bytes of the text of one query.
pub const MAX_QUERY_BYTES: usize = 512 * 1024;
/// Most values of one condition.
pub const MAX_QUERY_VALUES: usize = 10_000;
/// Most explorer filters of a view.
pub const MAX_FILTERS: usize = 64;
/// Most layers of a view.
pub const MAX_LAYERS: usize = 256;
/// Most entities that the layers of a view list by ID, together.
pub const MAX_LAYER_ENTITIES: usize = 50_000;
/// Most characters of the name of a layer.
pub const MAX_LAYER_NAME_CHARS: usize = 128;

/// Why a query is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryError {
    /// A name pattern over [`MAX_PATTERN_CHARS`].
    PatternTooLong { chars: usize },
    /// Anything else, with what is wrong.
    QueryInvalid(String),
}

impl QueryError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::PatternTooLong { .. } => "PatternTooLong",
            Self::QueryInvalid(_) => "QueryInvalid",
        }
    }
}
impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PatternTooLong { chars } => {
                write!(f, "PatternTooLong: {chars} characters, at most {MAX_PATTERN_CHARS}")
            }
            Self::QueryInvalid(why) => write!(f, "QueryInvalid: {why}"),
        }
    }
}
impl std::error::Error for QueryError {}

fn bad(why: impl Into<String>) -> QueryError {
    QueryError::QueryInvalid(why.into())
}

// ------------------------------------------------------------------ names

/// 257 states: how many parts of a pattern of 256 characters have matched.
type Bits = [u64; 5];

fn set(bits: &mut Bits, i: usize) {
    if let Some(word) = bits.get_mut(i / 64) {
        *word |= 1 << (i % 64);
    }
}

/// A compiled name pattern. Matching reads the name once and never goes back: every state that
/// the pattern can be in is one bit, so a hostile name costs no more than a plain one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glob {
    text: String,
    /// The states a character keeps, because a `*` stands there.
    stay: Bits,
    /// The states that any character moves on from (`?`).
    any: Bits,
    /// The states that one character moves on from: a table for ASCII, a map for the rest.
    ascii: Vec<Bits>,
    literal: BTreeMap<char, Bits>,
    parts: usize,
}

impl Glob {
    pub fn new(text: &str) -> Result<Self, QueryError> {
        let chars = text.chars().count();
        if chars > MAX_PATTERN_CHARS {
            return Err(QueryError::PatternTooLong { chars });
        }
        let mut out = Self {
            text: String::new(),
            stay: [0; 5],
            any: [0; 5],
            ascii: vec![[0; 5]; 128],
            literal: BTreeMap::new(),
            parts: 0,
        };
        for c in text.chars() {
            match c {
                // Two stars mean the same as one.
                '*' if out.text.ends_with('*') => continue,
                '*' => set(&mut out.stay, out.parts),
                '?' => {
                    set(&mut out.any, out.parts);
                    out.parts += 1;
                }
                c => {
                    let bits = match out.ascii.get_mut(c as usize) {
                        Some(bits) => bits,
                        None => out.literal.entry(c).or_default(),
                    };
                    set(bits, out.parts);
                    out.parts += 1;
                }
            }
            out.text.push(c);
        }
        Ok(out)
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the whole name matches.
    pub fn matches(&self, name: &str) -> bool {
        match self.parts {
            0..=63 => self.run::<1>(name),
            _ => self.run::<5>(name),
        }
    }

    /// Runs the first `W` words of the states; the others stay empty.
    fn run<const W: usize>(&self, name: &str) -> bool {
        let mut now = [0; W];
        if let Some(first) = now.first_mut() {
            *first = 1;
        }
        for c in name.chars() {
            let own = match self.ascii.get(c as usize) {
                Some(bits) => bits,
                None => self.literal.get(&c).unwrap_or(&[0; 5]),
            };
            let mut carry = 0;
            let mut alive = 0;
            for (((word, own), any), stay) in now.iter_mut().zip(own).zip(&self.any).zip(&self.stay) {
                let step = *word & (own | any);
                *word = (step << 1) | carry | (*word & stay);
                carry = step >> 63;
                alive |= *word;
            }
            if alive == 0 {
                return false;
            }
        }
        now.get(self.parts / 64).is_some_and(|word| word >> (self.parts % 64) & 1 == 1)
    }
}

// ------------------------------------------------------------------ queries

/// One entity of a document, as a filter sees it. Names and tags are untrusted text: they are
/// compared and never interpreted.
#[derive(Debug, Clone, Copy)]
pub struct EntityFacts<'a> {
    pub id: EntityId,
    pub kind: &'a str,
    /// One of [`STATUSES`], from the kernel.
    pub status: &'a str,
    pub name: &'a str,
    pub tags: &'a [String],
    /// Lower and upper corner in metres, where the entity has a place.
    pub bounds: Option<[[f64; 3]; 2]>,
}

/// Which entities are meant. See the module text for the language.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EntityQuery {
    ids: BTreeSet<EntityId>,
    kinds: BTreeSet<String>,
    statuses: BTreeSet<String>,
    tags: BTreeSet<String>,
    names: BTreeMap<String, Glob>,
    within: Option<[[f64; 3]; 2]>,
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Quoted(String),
    Equals,
    Comma,
}

fn tokens(text: &str) -> Result<Vec<Token>, QueryError> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '=' | ',' => {
                chars.next();
                out.push(if c == '=' { Token::Equals } else { Token::Comma });
            }
            '"' => {
                chars.next();
                let mut word = String::new();
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\')) => word.push(c),
                            _ => return Err(bad("a backslash must come before a quote or a backslash")),
                        },
                        Some(c) => word.push(c),
                        None => return Err(bad("a quote is not closed")),
                    }
                }
                out.push(Token::Quoted(word));
            }
            _ => {
                let mut word = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, '=' | ',' | '"') {
                        break;
                    }
                    word.push(c);
                    chars.next();
                }
                out.push(Token::Word(word));
            }
        }
    }
    Ok(out)
}

impl EntityQuery {
    /// Reads a query.
    pub fn parse(text: &str) -> Result<Self, QueryError> {
        if text.len() > MAX_QUERY_BYTES {
            return Err(bad(format!("longer than {MAX_QUERY_BYTES} bytes")));
        }
        let all = tokens(text)?;
        if all.is_empty() {
            return Err(bad("a query needs a condition such as type = mesh"));
        }
        let mut query = Self::default();
        let mut seen = BTreeSet::new();
        for part in all.split(|t| *t == Token::Word("and".into())) {
            let [Token::Word(field), Token::Equals, values @ ..] = part else {
                return Err(bad("each condition is <field> = <value>, joined by and"));
            };
            if !seen.insert(field.clone()) {
                return Err(bad(format!("{field} is given twice; write its values as a list")));
            }
            query.condition(field, values)?;
        }
        Ok(query)
    }

    /// The query for these entities.
    pub fn of_ids(ids: impl IntoIterator<Item = EntityId>) -> Self {
        Self { ids: ids.into_iter().collect(), ..Self::default() }
    }

    fn condition(&mut self, field: &str, values: &[Token]) -> Result<(), QueryError> {
        if field == "within" {
            let mut corners = [0.; 6];
            if values.len() != 6 {
                return Err(bad("within takes six numbers in metres"));
            }
            for (slot, v) in corners.iter_mut().zip(values) {
                let Token::Word(v) = v else { return Err(bad("within takes six numbers in metres")) };
                *slot =
                    v.parse().ok().filter(|v: &f64| v.is_finite()).ok_or_else(|| bad(format!("{v} is no number")))?;
            }
            let [a, b, c, d, e, f] = corners;
            if a > d || b > e || c > f {
                return Err(bad("the lower corner of within comes first"));
            }
            self.within = Some([[a, b, c], [d, e, f]]);
            return Ok(());
        }
        let mut list = Vec::new();
        for (i, token) in values.iter().enumerate() {
            match token {
                Token::Word(v) | Token::Quoted(v) if i % 2 == 0 => list.push(v.as_str()),
                Token::Comma if i % 2 == 1 => {}
                _ => return Err(bad(format!("the values of {field} are separated by commas"))),
            }
        }
        if list.is_empty() || values.last() == Some(&Token::Comma) {
            return Err(bad(format!("{field} needs a value")));
        }
        if list.len() > MAX_QUERY_VALUES {
            return Err(bad(format!("{field} has more than {MAX_QUERY_VALUES} values")));
        }
        let owned = || list.iter().map(|v| (*v).to_string()).collect::<BTreeSet<_>>();
        match field {
            "type" => self.kinds = owned(),
            "tag" => self.tags = owned(),
            "status" => {
                if let Some(v) = list.iter().find(|v| !STATUSES.contains(v)) {
                    return Err(bad(format!("{v} is not one of {}", STATUSES.join(", "))));
                }
                self.statuses = owned();
            }
            "id" => {
                let id = |v: &&str| EntityId::parse(v).map_err(|_| bad(format!("{v} is not an entity ID")));
                self.ids = list.iter().map(id).collect::<Result<_, _>>()?;
            }
            "name" => {
                for v in list {
                    let glob = Glob::new(v)?;
                    self.names.insert(glob.as_str().to_string(), glob);
                }
            }
            _ => return Err(bad(format!("{field} is not one of type, status, tag, name, id, within"))),
        }
        Ok(())
    }

    /// The canonical text: fields and values in one order, quotes only where they are needed.
    pub fn text(&self) -> String {
        fn word(v: &str) -> String {
            let plain = !v.is_empty() && v != "and" && !v.contains(|c: char| c.is_whitespace() || "=,\"\\".contains(c));
            if plain {
                v.to_string()
            } else {
                format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
            }
        }
        let mut parts = Vec::new();
        let mut add = |field: &str, values: Vec<String>| {
            if !values.is_empty() {
                parts.push(format!("{field} = {}", values.join(", ")));
            }
        };
        add("id", self.ids.iter().map(ToString::to_string).collect());
        add("name", self.names.keys().map(|v| word(v)).collect());
        add("status", self.statuses.iter().map(|v| word(v)).collect());
        add("tag", self.tags.iter().map(|v| word(v)).collect());
        add("type", self.kinds.iter().map(|v| word(v)).collect());
        if let Some([a, b]) = self.within {
            // -0 and 0 are the same place.
            let numbers = a.iter().chain(&b).map(|v| (v + 0.).to_string()).collect::<Vec<_>>();
            parts.push(format!("within = {}", numbers.join(" ")));
        }
        parts.join(" and ")
    }

    /// The same query without its condition on the status.
    pub fn for_any_status(&self) -> Self {
        Self { statuses: BTreeSet::new(), ..self.clone() }
    }

    /// Whether an answer needs the tags, or the bounds, of the entities.
    pub fn needs(&self) -> (bool, bool) {
        (!self.tags.is_empty(), self.within.is_some())
    }

    pub fn matches(&self, e: &EntityFacts<'_>) -> bool {
        let kind = |k: &String| e.kind == k || e.kind.strip_prefix(k.as_str()).is_some_and(|r| r.starts_with('.'));
        (self.ids.is_empty() || self.ids.contains(&e.id))
            && (self.kinds.is_empty() || self.kinds.iter().any(kind))
            && (self.statuses.is_empty() || self.statuses.contains(e.status))
            && (self.tags.is_empty() || e.tags.iter().any(|t| self.tags.contains(t)))
            && self
                .within
                .is_none_or(|[lo, hi]| e.bounds.is_some_and(|[a, b]| (0..3).all(|k| lo[k] <= a[k] && b[k] <= hi[k])))
            && (self.names.is_empty() || self.names.values().any(|g| g.matches(e.name)))
    }
}

// ------------------------------------------------------------------ filters and layers

/// What a filter does with an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterAction {
    /// Shows the entities it matches and says nothing about the others.
    Show,
    /// Hides the entities it matches and says nothing about the others.
    Hide,
    /// Shows the entities it matches and hides the others.
    Only,
}

impl FilterAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Hide => "hide",
            Self::Only => "only",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Show, Self::Hide, Self::Only].into_iter().find(|a| a.as_str() == text)
    }
}

/// A filter of the element explorer. A later filter has the higher ID.
#[derive(Debug, Clone, PartialEq)]
pub struct ExplorerFilter {
    pub id: u32,
    pub query: EntityQuery,
    pub action: FilterAction,
}

/// The entities of a layer.
#[derive(Debug, Clone, PartialEq)]
pub enum Members {
    Query(EntityQuery),
    Entities(BTreeSet<EntityId>),
}

/// A named set of entities that is shown and hidden together.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub id: u32,
    /// Untrusted text.
    pub name: String,
    pub members: Members,
    pub visible: bool,
}

impl Layer {
    fn holds(&self, e: &EntityFacts<'_>) -> bool {
        match &self.members {
            Members::Query(q) => q.matches(e),
            Members::Entities(ids) => ids.contains(&e.id),
        }
    }
}

/// The visible entities, ascending by ID (REQ-VIZ.VIEW.VISIB.MODEL-005).
///
/// The first of these that applies to an entity decides: its explicit rule; the last-added filter
/// that says something about it; the layers that hold it, which hide it if one of them is hidden.
/// Without any of them it is visible.
pub fn visible_entities<'a>(view: &ViewState, document: impl IntoIterator<Item = EntityFacts<'a>>) -> Vec<EntityId> {
    let rules: BTreeMap<EntityId, bool> = view.visibility.iter().map(|r| (r.entity, r.visible)).collect();
    let mut filters: Vec<&ExplorerFilter> = view.filters.iter().collect();
    filters.sort_by_key(|f| std::cmp::Reverse(f.id));
    let hidden: Vec<&Layer> = view.layers.iter().filter(|l| !l.visible).collect();
    let shows = |e: &EntityFacts<'_>| {
        if let Some(&rule) = rules.get(&e.id) {
            return rule;
        }
        let verdict = filters.iter().find_map(|f| match (f.action, f.query.matches(e)) {
            (FilterAction::Only, matched) => Some(matched),
            (FilterAction::Show, true) => Some(true),
            (FilterAction::Hide, true) => Some(false),
            _ => None,
        });
        // A layer that is shown changes nothing: visible is the default.
        verdict.unwrap_or_else(|| !hidden.iter().any(|l| l.holds(e)))
    };
    let mut out: Vec<EntityId> = document.into_iter().filter(shows).map(|e| e.id).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Whether evaluating a view needs the tags, or the bounds, of the entities.
pub fn needs(view: &ViewState) -> (bool, bool) {
    let layers = view.layers.iter().filter_map(|l| match &l.members {
        Members::Query(q) => Some(q),
        Members::Entities(_) => None,
    });
    let all = view.filters.iter().map(|f| &f.query).chain(layers).map(EntityQuery::needs);
    all.fold((false, false), |a, b| (a.0 || b.0, a.1 || b.1))
}

/// Whether a list of filters and layers is within its limits, for [`ViewState::validate`].
pub(super) fn check(view: &ViewState) -> Result<(), super::ViewStateError> {
    use super::ViewStateError as E;
    if view.filters.len() > MAX_FILTERS {
        return Err(E::LimitExceeded { field: "filters".into(), limit: MAX_FILTERS });
    }
    if view.layers.len() > MAX_LAYERS {
        return Err(E::LimitExceeded { field: "layers".into(), limit: MAX_LAYERS });
    }
    let empty = |q: &EntityQuery| *q == EntityQuery::default();
    if let Some(i) = view.filters.iter().position(|f| empty(&f.query)) {
        return Err(E::Malformed { field: format!("filters[{i}].query"), reason: "empty query".into() });
    }
    let mut members = 0;
    for (i, layer) in view.layers.iter().enumerate() {
        match &layer.members {
            Members::Entities(ids) => members += ids.len(),
            Members::Query(q) if empty(q) => {
                return Err(E::Malformed { field: format!("layers[{i}].query"), reason: "empty query".into() })
            }
            Members::Query(_) => {}
        }
        if members > MAX_LAYER_ENTITIES {
            return Err(E::LimitExceeded { field: format!("layers[{i}].entities"), limit: MAX_LAYER_ENTITIES });
        }
        if layer.name.chars().count() > MAX_LAYER_NAME_CHARS {
            return Err(E::LimitExceeded { field: format!("layers[{i}].name"), limit: MAX_LAYER_NAME_CHARS });
        }
    }
    let ids: Vec<u32> = view.filters.iter().map(|f| f.id).collect();
    if let Some(i) = super::first_duplicate(&ids) {
        return Err(E::DuplicateKey { field: format!("filters[{i}].id") });
    }
    let ids: Vec<u32> = view.layers.iter().map(|l| l.id).collect();
    if let Some(i) = super::first_duplicate(&ids) {
        return Err(E::DuplicateKey { field: format!("layers[{i}].id") });
    }
    Ok(())
}
