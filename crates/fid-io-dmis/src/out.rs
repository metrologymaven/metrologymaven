//! Reader for DMIS output files (spec node `IO.DMIS.OUT`): the feature actuals and tolerance results of a
//! parsed file as rows, with the numbers as written and the units in force.
//!
//! The reader interprets nothing. In particular it does not say whether the number of a size or distance
//! result is the measured size or its deviation from nominal: no source that the project may cite settles it
//! `[unverified]`. NIST IR 6252 only shows that its interpreter needs the nominal feature to write one.
//! [`TolRow::before`] lists the features that stand directly before a result. Its `OUTPUT`
//! statement names one feature and then its tolerances, and one known program writes them in that order; that does not prove which feature a result is about.

use crate::gdef::{self, GdefView, TolCategory, TolFlag, TolSpec};
use crate::lex::Token;
use crate::tree::{DmisTree, Node};
use std::collections::BTreeMap;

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
    /// The last definition of this label before the result.
    pub defined: Option<Definition>,
    pub flag: Option<TolFlag>,
    /// The datum labels, each with the feature that the file names for it.
    pub datums: Vec<(String, Option<String>)>,
    /// The feature actuals directly before this result, or before the results that it follows.
    pub before: Vec<String>,
    /// The unit of the numbers: that of lengths, or of angles for a tolerance between directions.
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
        crate::lex::TokenKind::Label { name, .. } => name.to_string(),
        _ => String::new(),
    }
}

/// Whether the number of a result of this kind is an angle: the tolerance between two directions is one, that
/// of an orientation is the width of a zone. `words` are in upper case.
pub fn is_angle(kind: TolSpec, words: &[String]) -> bool {
    kind.word == "ANGLB" || (kind.word == "CORTOL" && words.iter().any(|w| w == "ANGLE"))
}

fn unit_of(units: Option<&Units>, kind: TolSpec, words: &[String]) -> Option<String> {
    units.map(|u| if is_angle(kind, words) { u.angle.clone() } else { u.length.clone() })
}

/// Reads the rows of a parsed output file, in its order.
pub fn read_dmis_output(tree: &DmisTree) -> DmisOutput {
    let mut out = DmisOutput::default();
    let mut units: Option<Units> = None;
    let mut defined = BTreeMap::new();
    let mut datums: BTreeMap<String, String> = BTreeMap::new();
    let mut before: Vec<String> = Vec::new();
    let mut results_since = false;
    for node in &tree.statements {
        let line = node.pos().line;
        let statement = match node {
            Node::Statement(s) => s,
            Node::Comment(_) => continue,
            Node::Unknown(u) => {
                let what = u.keyword.as_deref().unwrap_or("").to_owned();
                out.unread.push(Unread { line, what, form_unknown: u.reason.is_some() });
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
                // The first one counts; a file that was written to twice has a header in its middle.
                match &*statement.class {
                    "dmismn" => out.header.dmismn.get_or_insert(fact),
                    "dmismd" => out.header.dmismd.get_or_insert(fact),
                    "filnam" => out.header.filnam.get_or_insert(fact),
                    _ => continue,
                };
            }
            Some(GdefView::Units(u)) => {
                let word = |t: &Token| t.ascii().unwrap_or_default().to_ascii_uppercase();
                units = Some(Units { length: word(u.length), angle: word(u.angle) });
            }
            Some(GdefView::Datum(d)) => {
                datums.insert(label_name(d.datum), label_name(d.feature));
            }
            Some(GdefView::Feat(f)) if f.actual => {
                if std::mem::take(&mut results_since) {
                    before.clear();
                }
                let kind = gdef::FEATURES.iter().find(|s| s.kind == f.kind).map_or("", |s| s.word);
                let label = f.label.name().to_owned();
                before.push(label.clone());
                out.features.push(FeatRow { label, kind, values: written(&f.values), units: units.clone(), line });
            }
            Some(GdefView::Tol(t)) if t.actual => {
                results_since = true;
                let label = t.label.name().to_owned();
                let of = |token: &&Token| {
                    let name = label_name(token);
                    let feature = datums.get(&name).cloned();
                    (name, feature)
                };
                out.tolerances.push(TolRow {
                    kind: t.kind,
                    values: written(&t.values),
                    words: upper(&t.words),
                    defined: defined.get(&label).cloned(),
                    flag: t.flag,
                    datums: t.refs.iter().map(of).collect(),
                    before: before.clone(),
                    unit: unit_of(units.as_ref(), t.kind, &upper(&t.words)),
                    line,
                    label,
                });
            }
            Some(GdefView::Tol(t)) => {
                let definition = Definition {
                    kind: t.kind,
                    values: written(&t.values),
                    words: upper(&t.words),
                    unit: unit_of(units.as_ref(), t.kind, &upper(&t.words)),
                    line,
                };
                defined.insert(t.label.name().to_owned(), definition);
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
