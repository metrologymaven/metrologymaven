//! Reader for DMIS output files (spec node `IO.DMIS.OUT`): the feature actuals and tolerance results of a
//! parsed file as rows, with the numbers as written and the units in force.
//!
//! The reader interprets nothing. In particular it does not say whether the number of a size or distance
//! result is the measured size or its deviation from nominal: no source that the project may cite settles it
//! `[unverified]`. NIST IR 6252 only shows that its interpreter needs the nominal feature to write one.
//! [`TolRow::before`] lists the features that stand directly before a result. Its `OUTPUT`
//! statement names one feature and then its tolerances, and one known program writes them in that order; that does not prove which feature a result is about.

use crate::gdef::{self, Coord, GdefView, Side, TolCategory, TolFlag, TolSpec};
use crate::lex::{Token, TokenKind};
use crate::tree::{DmisTree, Node, Unknown};
use std::collections::BTreeMap;
use std::sync::Arc;

pub use fid_io_reg::UntrustedText;

/// The name and version that a header statement gives, as untrusted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderFact {
    pub name: Option<UntrustedText>,
    pub version: Option<String>,
    pub line: u32,
}

/// What the header statements say. Which of them names the producing software is `[unverified]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeaderFacts {
    pub dmismn: Option<HeaderFact>,
    pub dmismd: Option<HeaderFact>,
    pub filnam: Option<HeaderFact>,
}

/// The unit words of the last `UNITS` statement, in upper case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Units {
    pub length: String,
    pub angle: String,
}

/// `FA(label)=FEAT/...`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatRow {
    pub label: String,
    /// The kind word in upper case.
    pub kind: &'static str,
    /// The numbers as written. Which of them are lengths and which are angles is not said.
    pub values: Vec<String>,
    /// Cartesian or polar, if the statement says it.
    pub coord: Option<Coord>,
    pub side: Option<Side>,
    /// Other words in upper case.
    pub words: Vec<String>,
    /// The features of a pattern or compound.
    pub members: Vec<String>,
    pub units: Option<Units>,
    pub line: u32,
}

/// The `T(label)=TOL/...` that was in force for a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub kind: TolSpec,
    pub values: Vec<String>,
    pub words: Vec<String>,
    pub unit: Option<String>,
    pub line: u32,
}

/// `TA(label)=TOL/...`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TolRow {
    pub label: String,
    pub kind: TolSpec,
    /// The numbers as written.
    pub values: Vec<String>,
    /// Modifier words in upper case, among them the axis of a coordinate.
    pub words: Vec<String>,
    /// For each word how many datums stand before it: a condition may be that of a datum.
    pub words_after: Vec<usize>,
    /// The last definition of this label before the result.
    pub defined: Option<Arc<Definition>>,
    pub flag: Option<TolFlag>,
    /// The datum labels, each with the feature that the file names for it.
    pub datums: Vec<(String, Option<String>)>,
    /// The feature actuals directly before this result, or before the results that it follows.
    pub before: Arc<[String]>,
    /// The unit of the numbers: that of lengths, or of angles for a tolerance between directions. None if no
    /// statement gives it, if the last one that would is not understood, or if the numbers are of both kinds.
    pub unit: Option<String>,
    pub line: u32,
}

/// A statement that gave no row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    pub line: u32,
    /// Its class, or its keyword if the grammar does not know it.
    pub what: String,
    /// The keyword is known, but not in this form.
    pub form_unknown: bool,
}

/// What a DMIS output file says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DmisOutput {
    pub header: HeaderFacts,
    pub features: Vec<FeatRow>,
    pub tolerances: Vec<TolRow>,
    pub unread: Vec<Unread>,
}

fn written(tokens: &[&Token]) -> Vec<String> {
    tokens.iter().filter_map(|t| t.ascii()).map(str::to_owned).collect()
}

fn upper(tokens: &[&Token]) -> Vec<String> {
    written(tokens).into_iter().map(|w| w.to_ascii_uppercase()).collect()
}

fn label_name(token: &Token) -> String {
    match &token.kind {
        TokenKind::Label { name, .. } => name.to_string(),
        _ => String::new(),
    }
}

/// Whether the number of a result of this kind is an angle: the tolerance between two directions is one, that
/// of an orientation is the width of a zone. `words` are in upper case.
pub fn is_angle(kind: TolSpec, words: &[String]) -> bool {
    kind.word == "ANGLB" || (kind.word == "CORTOL" && words.iter().any(|w| w == "ANGLE"))
}

fn unit_of(units: Option<&Units>, kind: TolSpec, words: &[String], values: usize) -> Option<String> {
    // The tolerance of an angle by a zone names the width of the zone and the angle.
    let units = units.filter(|_| !(kind.word == "ANGLR" && values > 1));
    units.map(|u| if is_angle(kind, words) { u.angle.clone() } else { u.length.clone() })
}

/// What earlier statements say about later ones.
#[derive(Default)]
struct State {
    units: Option<Units>,
    defined: BTreeMap<String, Arc<Definition>>,
    datums: BTreeMap<String, String>,
    /// The feature actuals before the next result, and the same as the results share it.
    before: Vec<String>,
    shared: Option<Arc<[String]>>,
    results_since: bool,
}

impl State {
    fn feature(&mut self, label: String) {
        if std::mem::take(&mut self.results_since) {
            self.before.clear();
        }
        self.before.push(label);
        self.shared = None;
    }

    fn before(&mut self) -> Arc<[String]> {
        self.results_since = true;
        Arc::clone(self.shared.get_or_insert_with(|| self.before.as_slice().into()))
    }

    /// A statement that is not understood still ends what the earlier one of its kind said: an old unit,
    /// limit, datum or feature must not stand for a new one.
    fn unread(&mut self, statement: &Unknown) {
        let labels: Vec<(&str, &str)> = statement
            .tokens
            .iter()
            .filter_map(|t| match &t.kind {
                TokenKind::Label { prefix, name } => Some((&**prefix, &**name)),
                _ => None,
            })
            .collect();
        match (statement.keyword.as_deref(), labels.first()) {
            (Some("UNITS"), _) => self.units = None,
            (Some("FEAT"), Some(("FA", name))) => self.feature((*name).to_owned()),
            (Some("FEAT"), None) => self.feature(String::new()),
            (Some("TOL"), Some(("TA", _))) => self.results_since = true,
            (Some("TOL"), Some(("T", name))) => {
                self.defined.remove(*name);
            }
            (Some("TOL"), _) => self.defined.clear(),
            (Some("DATDEF"), _) => {
                for (_, name) in labels.iter().filter(|(prefix, _)| ["DAT", "DA", "D"].contains(prefix)) {
                    self.datums.remove(*name);
                }
            }
            _ => {}
        }
    }
}

/// Whether a statement that is not understood begins like a feature, a tolerance or a datum: then it may be a
/// result that is lost.
fn may_be_a_row(statement: &Unknown) -> bool {
    let word = statement.keyword.as_deref();
    statement.reason.is_some() || word.is_some_and(|w| ["FA", "F", "TA", "T", "DAT", "DA", "D"].contains(&w))
}

/// Reads the rows of a parsed output file, in its order. After `ENDFIL` or a second header nothing that stood
/// before counts any more: such a file was written to twice.
pub fn read_dmis_output(tree: &DmisTree) -> DmisOutput {
    let mut out = DmisOutput::default();
    let mut state = State::default();
    for node in &tree.statements {
        let line = node.pos().line;
        let statement = match node {
            Node::Statement(s) => s,
            Node::Comment(_) => continue,
            Node::Unknown(u) => {
                state.unread(u);
                let what = u.keyword.as_deref().unwrap_or("").to_owned();
                out.unread.push(Unread { line, what, form_unknown: may_be_a_row(u) });
                continue;
            }
        };
        match gdef::view(statement) {
            Some(GdefView::Header(h)) => {
                let fact = HeaderFact {
                    name: h.name.and_then(Token::untrusted_text),
                    version: h.version.and_then(Token::ascii).map(str::to_owned),
                    line,
                };
                let first = match &*statement.class {
                    "dmismn" => &mut out.header.dmismn,
                    "dmismd" => &mut out.header.dmismd,
                    "filnam" => &mut out.header.filnam,
                    _ => {
                        state = State::default();
                        continue;
                    }
                };
                if first.is_none() {
                    *first = Some(fact);
                } else {
                    if &*statement.class == "dmismn" {
                        state = State::default();
                    }
                    out.unread.push(Unread { line, what: statement.class.to_string(), form_unknown: false });
                }
            }
            Some(GdefView::Units(u)) => {
                let word = |t: &Token| t.ascii().unwrap_or_default().to_ascii_uppercase();
                state.units = Some(Units { length: word(u.length), angle: word(u.angle) });
            }
            Some(GdefView::Datum(d)) => {
                state.datums.insert(label_name(d.datum), label_name(d.feature));
            }
            Some(GdefView::Feat(f)) if f.actual => {
                let label = f.label.name().to_owned();
                state.feature(label.clone());
                out.features.push(FeatRow {
                    label,
                    kind: gdef::FEATURES.iter().find(|s| s.kind == f.kind).map_or("", |s| s.word),
                    values: written(&f.values),
                    coord: f.coord,
                    side: f.side,
                    words: upper(&f.minor),
                    members: f.refs.iter().copied().map(label_name).collect(),
                    units: state.units.clone(),
                    line,
                });
            }
            Some(GdefView::Tol(t)) if t.actual => {
                let label = t.label.name().to_owned();
                let words = upper(&t.words);
                let of = |token: &&Token| {
                    let name = label_name(token);
                    let feature = state.datums.get(&name).cloned();
                    (name, feature)
                };
                let datums = t.refs.iter().map(of).collect();
                let place = |t: &Token| (t.pos.line, t.pos.col);
                // Words and datums both stand in the order of the statement.
                let mut refs = t.refs.iter().peekable();
                let mut passed = 0_usize;
                let mut earlier = |word: &&Token| {
                    while refs.next_if(|r| place(r) < place(word)).is_some() {
                        passed = passed.saturating_add(1);
                    }
                    passed
                };
                out.tolerances.push(TolRow {
                    kind: t.kind,
                    values: written(&t.values),
                    words_after: t.words.iter().map(&mut earlier).collect(),
                    defined: state.defined.get(&label).cloned(),
                    flag: t.flag,
                    datums,
                    before: state.before(),
                    unit: unit_of(state.units.as_ref(), t.kind, &words, t.values.len()),
                    words,
                    line,
                    label,
                });
            }
            Some(GdefView::Tol(t)) => {
                let words = upper(&t.words);
                let definition = Definition {
                    kind: t.kind,
                    values: written(&t.values),
                    unit: unit_of(state.units.as_ref(), t.kind, &words, t.values.len()),
                    words,
                    line,
                };
                state.defined.insert(t.label.name().to_owned(), Arc::new(definition));
            }
            // The nominal of a feature, and text for people.
            Some(GdefView::Feat(_) | GdefView::Text(_)) | None => {
                let what = statement.class.to_string();
                out.unread.push(Unread { line, what, form_unknown: false });
            }
        }
    }
    out
}

/// Whether the number of a result of this kind is the size of a zone, which cannot be mistaken for the
/// deviation of a size. `[unverified]` for each kind.
pub fn is_zone(kind: TolSpec) -> bool {
    !matches!(kind.word, "DISTB" | "ANGLB" | "CORTOL") && kind.category != TolCategory::Size
}
