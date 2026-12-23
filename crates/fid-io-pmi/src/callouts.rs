//! The texts of callouts, compared with what the file has as data (REQ-IO.CAD.PMI.DIM-021,
//! REQ-IO.CAD.PMI.DAT-012 and REQ-IO.CAD.PMI.TOL-018).
//!
//! A callout only raises doubts. No value is ever taken from one. The notation is provisional
//! ([`crate::dim::INTERPRETATION`]).

use crate::dat::{BoxMember, DatMapOut, DatumBox, DatumDoubt, DatumModifier};
use crate::dim::{number, DimMapOut, Doubt, Remark, REMARK_COST, TEXT_COST};
use crate::read::Meter;
use crate::tol::{MappedSegment, MappedTolerance, TolMapOut, ToleranceDoubt};
use crate::{CalloutKind, PmiCallout, PmiError, PmiGraph, PmiKind, INDEX_COST};
use fid_gdt::chars::model::charac::ToleranceLimits;
use fid_gdt::chars::model::enums::{ExtentValue, MaterialModifier};
use fid_gdt::chars::model::fcf::{Extent, Patch, PerUnit, ZoneShape};
use fid_gdt::chars::model::{CharacteristicKind, Length, QifKind};
use fid_geo_frame::units::{AngleUnit, AuthoredQuantity, LengthUnit, Unit};
use fid_io_reg::UntrustedText;
use fid_io_step::StepText;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The name of the remark that has the text of a callout.
pub const REMARK: &str = "callout";
/// Longer texts are told and not compared.
const MAX_BYTES: usize = 4096;

/// The text of the file itself. The display view, the only one there is, can be undone.
pub(crate) fn raw(t: &StepText) -> String {
    let shown = t.to_untrusted().as_display().to_string();
    let mut out = String::with_capacity(shown.len());
    let mut rest = shown.as_str();
    while let Some((before, after)) = rest.split_once('\\') {
        out.push_str(before);
        let code = after.strip_prefix("u{").and_then(|a| a.split_once('}'));
        let char = code.and_then(|(hex, tail)| Some((char::from_u32(u32::from_str_radix(hex, 16).ok()?)?, tail)));
        match (char, after.strip_prefix('\\')) {
            (Some((c, tail)), _) => {
                out.push(c);
                rest = tail;
            }
            (None, tail) => {
                out.push('\\');
                rest = tail.unwrap_or(after);
            }
        }
    }
    out.push_str(rest);
    out
}

/// The pieces of a text as one, with a space between them, and with the line breaks that exporters
/// write as a backslash and an n, or as `/n` between spaces.
pub(crate) fn lines(pieces: &[StepText]) -> String {
    let text = pieces.iter().map(raw).collect::<Vec<_>>().join(" ").replace("\\n", "\n");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some((before, after)) = rest.split_once("/n") {
        let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
        if space(before.chars().next_back()) && space(after.chars().next()) {
            out.push_str(before.strip_suffix(' ').unwrap_or(before));
            out.push('\n');
            rest = after.strip_prefix(' ').unwrap_or(after);
        } else {
            out.push_str(before);
            out.push_str("/n");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Words for comparisons: without case and without a difference between spaces.
pub(crate) fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_uppercase()
}

const TAGS: &[&str] = &["FCF", "DIM", "DTM", "TXT", "NOTE", "AAS"];

/// A block of a callout: its tag, and its rows of fields.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    pub(crate) tag: Option<&'static str>,
    pub(crate) rows: Vec<Vec<String>>,
}

impl Block {
    /// The words with spaces and line breaks.
    pub(crate) fn words(&self) -> String {
        let row = |r: &Vec<String>| r.iter().filter(|f| !f.is_empty()).cloned().collect::<Vec<_>>().join(" ");
        self.rows.iter().map(row).collect::<Vec<_>>().join("\n").trim().to_string()
    }

    fn is(&self, tag: &str) -> bool {
        self.tag == Some(tag)
    }

    fn is_words(&self) -> bool {
        self.is("TXT") || self.is("NOTE")
    }
}

/// Takes the text of a callout apart.
pub(crate) fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let (part, more) = match rest.split_once("\\x") {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };
        let part = part.strip_prefix("\\n").unwrap_or(part);
        let tag = TAGS.iter().find_map(|t| {
            let after = part.strip_prefix(*t)?;
            let after = if after.is_empty() {
                after
            } else {
                after.strip_prefix("\\w").or_else(|| after.strip_prefix("\\n"))?
            };
            Some((*t, after))
        });
        let symbol = part.split("\\w").next().is_some_and(|f| kinds(f.trim()).is_some());
        let (tag, body) = tag.map_or((symbol.then_some("FCF"), part), |(t, b)| (Some(t), b));
        let rows = |body: &str| -> Vec<Vec<String>> {
            let field = |f: &str| f.replace("\\u", " ").trim().to_string();
            let split = |r: &str| r.split("\\w").map(field).collect();
            body.replace('\n', "\\n").split("\\n").map(split).collect()
        };
        let mut block = Block { tag, rows: rows(body) };
        // After words beside a frame, a row with fields belongs to the frame again.
        let in_frame = out.iter().any(|b: &Block| b.is("FCF"));
        if in_frame && block.is_words() {
            let at = block.rows.iter().position(|r| r.len() > 1).unwrap_or(block.rows.len());
            let frame = block.rows.split_off(at);
            out.push(block);
            if !frame.is_empty() {
                // Without a symbol, like the second row of a frame.
                let mut rows = vec![vec![String::new()]];
                rows.extend(frame);
                out.push(Block { tag: Some("FCF"), rows });
            }
        } else if tag.is_some() || !block.words().is_empty() {
            out.push(block);
        }
        match more {
            Some(m) => rest = m,
            None => return out,
        }
    }
}

/// The text of a callout for a person.
pub(crate) fn told(text: &str) -> String {
    // What the mark of a block without words means is not known for certain.
    let words = |b: &Block| match b.words() {
        w if w.is_empty() => b.tag.unwrap_or_default().to_string(),
        w => w,
    };
    blocks(text).iter().map(words).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("\n")
}

/// The sign in front of a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sign {
    None,
    Both,
    Plus,
    Minus,
    /// Behind another number without a space: a second limit, or a deviation below.
    Joined,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Number {
        sign: Sign,
        text: String,
        degrees: bool,
    },
    /// How often something is there.
    Count,
    /// The sign of a diameter or radius: `⌀`, `S⌀`, `R`, `SR` or `CR`.
    Size(&'static str),
    Symbol(char),
    /// The code of a thread, which can look like a fit.
    Code(String),
    Word(String),
}

/// Whether it is a letter of a word. Letters in a circle are signs.
fn is_letter(c: char) -> bool {
    c.is_alphabetic() && !('Ⓐ'..='ⓩ').contains(&c)
}

/// A unit or a fit that is written behind a number without a space.
fn suffix(tail: &str) -> Option<&str> {
    let word = tail.split(|c: char| !c.is_ascii_alphanumeric()).next()?;
    (matches!(word, "mm" | "MM" | "in" | "IN") || is_fit(word)).then_some(word)
}

/// The signs of sizes. Exporters use several characters for one.
fn size_sign(rest: &str) -> Option<(&'static str, usize)> {
    const DIAMETER: &[char] = &['⌀', '∅', 'Ø', 'ø', 'Φ', 'φ', 'ϕ'];
    let first = rest.chars().next()?;
    if DIAMETER.contains(&first) {
        return Some(("⌀", first.len_utf8()));
    }
    let second = rest.strip_prefix('S').and_then(|r| r.chars().next()).filter(|c| DIAMETER.contains(c));
    if let Some(c) = second {
        return Some(("S⌀", c.len_utf8().saturating_add(1)));
    }
    let letters = rest.split(|c: char| !is_letter(c)).next().unwrap_or_default();
    ["R", "SR", "CR"].into_iter().find(|s| *s == letters).map(|s| (s, s.len()))
}

/// The token of a number that a thread or a fraction begins with, and what is behind it.
fn code(rest: &str) -> Option<(String, &str)> {
    let end = |s: &str| s.find(char::is_whitespace).unwrap_or(s.len());
    let (word, tail) = rest.split_at_checked(end(rest))?;
    // `45°30'` is read by nobody here.
    if word.split_once('°').is_some_and(|(_, m)| m.starts_with(|c: char| c.is_ascii_digit())) {
        return Some((word.to_string(), tail));
    }
    let number = word.strip_prefix('M').is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()));
    if number {
        // `M3 x 0.5-6g`: the pitch is no size.
        let pitch = tail.trim_start().strip_prefix(['x', 'X']).map(str::trim_start);
        let pitch = pitch.filter(|p| p.starts_with(|c: char| c.is_ascii_digit() || c == '.'));
        return Some(match pitch.and_then(|p| p.split_at_checked(end(p))) {
            Some((p, tail)) => (format!("{word} x {p}"), tail),
            None => (word.to_string(), tail),
        });
    }
    // `1/4-20`, but not `0.1/25`.
    let (a, b) = word.split_once('/')?;
    let whole = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let below: String = b.chars().take_while(char::is_ascii_digit).collect();
    (whole(a) && !below.is_empty()).then(|| (word.to_string(), tail))
}

fn tokens(text: &str, frame: bool) -> Vec<Token> {
    let text = text.replace("+/-", "±").replace('×', "x");
    let text = text.as_str();
    let mut out: Vec<Token> = Vec::new();
    let mut rest = text;
    let mut sign = Sign::None;
    let mut spaced = true;
    while let Some(c) = rest.chars().next() {
        let after = rest.get(c.len_utf8()..).unwrap_or_default();
        if c.is_whitespace() {
            rest = after;
            spaced = true;
            continue;
        }
        let digit = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
        if let Some((word, tail)) = code(rest)
            .filter(|_| !frame && sign == Sign::None && (digit(rest) || spaced || out.last() == Some(&Token::Count)))
        {
            out.push(Token::Code(word));
            rest = tail;
            spaced = false;
            continue;
        }
        if digit(rest) || (c == '.' && digit(after)) {
            let whole = rest.bytes().take_while(u8::is_ascii_digit).count();
            // `1,250.5`: the comma parts the thousands.
            let group = rest.get(whole..).and_then(|t| t.strip_prefix(',')).filter(|t| {
                t.bytes().take_while(u8::is_ascii_digit).count() == 3 && t.get(3..).is_some_and(|t| t.starts_with('.'))
            });
            let thousands = group.is_some();
            let whole = if thousands { whole.saturating_add(4) } else { whole };
            let tail = rest.get(whole..).unwrap_or_default();
            // A decimal comma, but not that of a list.
            let point = tail.strip_prefix('.').or_else(|| tail.strip_prefix(',').filter(|t| digit(t)));
            let part = point.map_or(0, |t| t.bytes().take_while(u8::is_ascii_digit).count().saturating_add(1));
            let (text, tail) = rest.split_at_checked(whole.saturating_add(part)).unwrap_or((rest, ""));
            let x = tail.trim_start().strip_prefix(['x', 'X']);
            // `4X` and `2X 6H7`, but not `25 x 20` and not `4XY`.
            let sized = |x: &str| {
                let next = x.trim_start();
                let fit = next.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
                digit(next) && !(tail.starts_with('X') && x.starts_with(' ') && suffix(fit).is_some_and(is_fit))
            };
            let counts = x.is_some_and(|x| !sized(x) && !x.starts_with(|c: char| c.is_lowercase()));
            if let (Some(x), true, 0, Sign::None) = (x, counts, part, sign) {
                out.push(Token::Count);
                rest = x;
            } else if let Some(word) = suffix(tail) {
                out.push(Token::Number {
                    sign,
                    text: if thousands { text.replace(',', "") } else { text.replace(',', ".") },
                    degrees: false,
                });
                out.push(Token::Word(word.to_string()));
                rest = tail.get(word.len()..).unwrap_or_default();
            } else if tail.starts_with(is_letter) && !x.is_some_and(digit) {
                let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
                let (word, tail) = tail.split_at_checked(end).unwrap_or((tail, ""));
                out.push(Token::Word(format!("{text}{word}")));
                rest = tail;
            } else {
                let tail_after = tail.strip_prefix('°');
                out.push(Token::Number {
                    sign,
                    text: if thousands { text.replace(',', "") } else { text.replace(',', ".") },
                    degrees: tail_after.is_some(),
                });
                rest = tail_after.unwrap_or(tail);
            }
            sign = Sign::None;
            spaced = false;
            continue;
        }
        let next = after.trim_start();
        let numeric = digit(next) || next.strip_prefix('.').is_some_and(digit);
        let before = match out.last() {
            Some(Token::Number { sign, .. }) => Some(*sign),
            _ => None,
        };
        match c {
            '±' if numeric => sign = Sign::Both,
            '+' if numeric => sign = Sign::Plus,
            '-' | '−' | '–' if numeric => {
                let gap = after.starts_with(char::is_whitespace);
                sign = match before {
                    Some(Sign::None) if !spaced || gap => Sign::Joined,
                    _ => Sign::Minus,
                };
            }
            _ => {
                if let Some((s, len)) = size_sign(rest) {
                    out.push(Token::Size(s));
                    rest = rest.get(len..).unwrap_or_default();
                    spaced = false;
                    continue;
                }
                let end = match c {
                    '<' => rest.find('>').map_or(c.len_utf8(), |i| i.saturating_add(1)),
                    // `25 x 20` and `25x20`.
                    'x' | 'X' if numeric => 1,
                    _ if is_letter(c) || c.is_ascii_digit() => rest.find(char::is_whitespace).unwrap_or(rest.len()),
                    _ => 0,
                };
                sign = Sign::None;
                if end > 0 {
                    let (word, tail) = rest.split_at_checked(end).unwrap_or((rest, ""));
                    out.push(Token::Word(word.to_string()));
                    rest = tail;
                    spaced = false;
                    continue;
                }
                out.push(Token::Symbol(c));
            }
        }
        rest = after;
        spaced = false;
    }
    out
}

/// A number of a callout in the unit of `unit`, in SI units, and half of its last digit.
fn si(text: &str, unit: Unit) -> Option<(f64, f64)> {
    let text = if text.starts_with('.') { format!("0{text}") } else { text.to_string() };
    let value = number(&text, unit, 0).ok()?.quantity.si();
    let one = number("1", unit, 0).ok()?.quantity.si();
    let decimals = text.split_once('.').map_or(0, |(_, d)| d.len());
    let half = match i32::try_from(decimals) {
        Ok(d) if d >= 2 => 0.5 * 10f64.powi(-d) * one,
        _ => 0.0,
    };
    Some((value, half))
}

fn close(a: f64, b: f64, more: f64) -> bool {
    (a - b).abs() <= more * (1.0 + 1e-6) + 1e-9 * a.abs().max(b.abs())
}

/// Whether a number of a callout is this one, digit for digit but for zeros.
fn same(text: &str, q: &AuthoredQuantity) -> bool {
    si(text, q.unit()).is_some_and(|(v, _)| close(v, q.si(), 0.0))
}

/// What a comparison found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Found {
    differs: bool,
    more: bool,
}

/// Counts what the comparisons may cost, and says whether the text is compared at all.
fn afford(c: &PmiCallout, meter: &mut Meter) -> Result<bool, PmiError> {
    let bytes = u64::try_from(c.text.len()).unwrap_or(u64::MAX);
    let items = u64::try_from(c.about.len()).unwrap_or(u64::MAX).saturating_add(1);
    // Each item gets the text at most once.
    meter.step(bytes.saturating_mul(items))?;
    meter.charge(TEXT_COST.saturating_mul(bytes).saturating_add(REMARK_COST).saturating_mul(items))?;
    Ok(c.text.len() <= MAX_BYTES)
}

fn remark(c: &PmiCallout) -> Remark {
    let text = match c.what {
        CalloutKind::Text => told(&raw(&c.text)),
        CalloutKind::Datums => format!("datums: {}", raw(&c.text)),
    };
    Remark { entity: c.entity, what: REMARK, text: UntrustedText::from_string(text) }
}

/// The words that a result has as remarks already.
struct Known {
    /// Each with a space at both ends.
    texts: Vec<String>,
    cost: u64,
}

impl Known {
    fn of<'a>(remarks: impl Iterator<Item = &'a Remark>, meter: &mut Meter) -> Result<Known, PmiError> {
        let mut out = Known { texts: Vec::new(), cost: 1 };
        for r in remarks {
            meter.step(1)?;
            if matches!(r.what, "text" | "text_on_these_faces" | "modifier") {
                let bytes = u64::try_from(r.text.len()).unwrap_or(u64::MAX);
                meter.step(bytes)?;
                meter.charge(TEXT_COST.saturating_mul(bytes).saturating_add(INDEX_COST))?;
                out.texts.push(format!(" {} ", plain(&r.text.as_display().to_string().replace("\\u{a}", " "))));
                out.cost = out.cost.saturating_add(bytes.saturating_add(1));
            }
        }
        Ok(out)
    }

    fn has(&self, words: &str, meter: &mut Meter) -> Result<bool, PmiError> {
        meter.step(self.cost)?;
        let words = format!(" {} ", plain(words));
        Ok(self.texts.iter().any(|t| t.contains(&words)))
    }
}

fn of_kind<'a>(graph: &'a PmiGraph, c: &'a PmiCallout, kind: PmiKind) -> impl Iterator<Item = u64> + 'a {
    c.about.iter().copied().filter(move |n| graph.items.get(n).is_some_and(|i| i.kind == kind))
}

// Dimensions.

/// A dimension as a callout shows it.
struct Shown<'a> {
    kind: QifKind,
    unit: Unit,
    nominal: Option<&'a AuthoredQuantity>,
    ends: [Option<f64>; 2],
    as_limits: bool,
    fit: Option<String>,
    basic: bool,
    reference: bool,
}

fn shown(out: &DimMapOut, at: (u8, usize)) -> Option<Shown<'_>> {
    let (list, i) = at;
    let plain = match list {
        0 => {
            let m = out.characteristics.get(i)?;
            let parts = m.characteristic.parts();
            let nominal = m.value.as_ref().map(|v| &v.quantity);
            let mut s = Shown {
                kind: if let CharacteristicKind::Qif(k) = parts.kind { k } else { return None },
                unit: Unit::Angle(AngleUnit::Deg),
                nominal,
                ends: [None; 2],
                as_limits: false,
                fit: None,
                basic: false,
                reference: false,
            };
            let mut unit = nominal.map(AuthoredQuantity::unit);
            match &parts.dimension.as_ref()?.limits {
                ToleranceLimits::Linear(l) => {
                    s.ends = [&l.min, &l.max].map(|v| v.as_ref().map(|v| v.quantity().si()));
                    s.as_limits = l.as_limits;
                    unit = unit.or_else(|| l.max.as_ref().or(l.min.as_ref()).map(|v| v.quantity().unit()));
                }
                ToleranceLimits::Angular(l) => {
                    s.ends = [&l.min, &l.max].map(|v| v.as_ref().map(|v| v.quantity().si()));
                    s.as_limits = l.as_limits;
                    unit = unit.or_else(|| l.max.as_ref().or(l.min.as_ref()).map(|v| v.quantity().unit()));
                }
                ToleranceLimits::Fit(f) => s.fit = Some(format!("{}{}", f.form.as_str(), f.grade.as_str())),
                _ => {}
            }
            s.unit = unit?;
            return Some(s);
        }
        1 => out.basics.get(i)?,
        _ => out.untoleranced.get(i)?,
    };
    let nominal = plain.value.as_ref().map(|v| &v.quantity);
    Some(Shown {
        kind: plain.kind,
        unit: nominal?.unit(),
        nominal,
        ends: [None; 2],
        as_limits: false,
        fit: None,
        basic: list == 1,
        reference: plain.reference,
    })
}

fn dim_remarks(out: &mut DimMapOut, at: (u8, usize)) -> Option<(&mut Vec<Remark>, &mut Vec<Doubt>)> {
    let (list, i) = at;
    match list {
        0 => out.characteristics.get_mut(i).map(|m| (&mut m.remarks, &mut m.doubts)),
        1 => out.basics.get_mut(i).map(|m| (&mut m.remarks, &mut m.doubts)),
        _ => out.untoleranced.get_mut(i).map(|m| (&mut m.remarks, &mut m.doubts)),
    }
}

/// A deviation: whether it is below zero, and its number.
type Deviation = (bool, String);
/// The deviations of a size in the order of the text. A missing one is zero.
type Deviations = (Deviation, Option<Deviation>);

/// A size of a callout with what belongs to it.
#[derive(Debug, Default)]
struct Entry {
    sign: Option<&'static str>,
    depth: bool,
    text: String,
    degrees: bool,
    /// A unit that is written behind it.
    unit: Option<Unit>,
    /// A number that follows with a stroke: a second limit, or a deviation below.
    joined: Option<String>,
    deviations: Option<Deviations>,
    /// The code of a fit, or those of the hole and the shaft.
    fit: Vec<String>,
    /// A code behind it that is a fit or a thread.
    code: Option<String>,
    /// It has the sign of a counterbore or countersink.
    seat: bool,
    /// `MAX` (true) or `MIN`.
    side: Option<bool>,
    brackets: bool,
    parentheses: bool,
}

#[derive(Debug, Default)]
struct Entries {
    all: Vec<Entry>,
    /// Words that belong to no size.
    words: BTreeSet<String>,
    /// Codes that can be a fit or a thread, in the order of the text, each with the size right in
    /// front of it.
    codes: Vec<(String, Option<usize>)>,
    /// There is a sign or a number that was not understood.
    unknown: bool,
    /// It says how often something is there.
    counts: bool,
}

impl Entries {
    /// Gives the last sizes the deviations that follow them. In a stacked callout several sizes
    /// come first and then the deviations of each.
    fn give(&mut self, deviations: &mut Vec<Deviations>, brackets: bool) {
        let is_free = |e: &Entry| e.deviations.is_none() && e.joined.is_none();
        // Outside of brackets they belong to a size outside of brackets, if there is one.
        let outside = !brackets && self.all.iter().any(|e| is_free(e) && !e.brackets);
        let free = self.all.iter_mut().filter(|e| is_free(e) && !(outside && e.brackets));
        let mut free: Vec<&mut Entry> = free.collect();
        let from = free.len().saturating_sub(deviations.len());
        self.unknown |= free.len() < deviations.len();
        for (e, d) in free.drain(from..).zip(deviations.drain(..)) {
            e.deviations = Some(d);
        }
        deviations.clear();
    }

    /// Adds a deviation to those that wait for their size.
    fn deviation(&mut self, open: &mut Vec<Deviations>, new: Deviation) {
        // `⌀20-0.1-0.2`: what looked like a second limit was the first of two deviations.
        if let (true, Some(joined)) = (open.is_empty(), self.all.last_mut().and_then(|e| e.joined.take())) {
            open.push(((true, joined), None));
        }
        let waiting = self.all.iter().filter(|e| e.deviations.is_none() && e.joined.is_none()).count();
        let count = open.len();
        match open.last_mut() {
            // Two of one sign are a pair as well, if no other size waits for the second.
            Some((first, second @ None)) if first.0 != new.0 || waiting <= count => *second = Some(new),
            _ => open.push((new, None)),
        }
    }

    fn of(tokens: Vec<Token>) -> Entries {
        let mut out = Entries::default();
        let mut marks: VecDeque<Option<&'static str>> = VecDeque::new();
        let mut open: Vec<Deviations> = Vec::new();
        let (mut brackets, mut parentheses) = (false, false);
        let mut before = None;
        let mut seat = false;
        let mut tokens = tokens.into_iter().peekable();
        while let Some(t) = tokens.next() {
            // `⌀20 0/-0.1`: a zero with a signed number behind it is a deviation.
            if t == Token::Symbol('/') && matches!(open.last(), Some((_, None))) {
                continue;
            }
            let after = tokens.peek().is_some_and(|t| match t {
                Token::Number { sign, .. } => matches!(sign, Sign::Plus | Sign::Minus | Sign::Joined),
                Token::Symbol('/') => true,
                _ => false,
            });
            let kind = match &t {
                Token::Number { .. } => Some('0'),
                Token::Symbol('/') if before == Some('H') => Some('/'),
                Token::Word(w) if is_fit(w) => Some('H'),
                Token::Word(w) if before == Some('0') && matches!(w.as_str(), "mm" | "MM" | "in" | "IN") => before,
                _ => None,
            };
            let last = std::mem::replace(&mut before, kind);
            match t {
                Token::Number { sign: Sign::None, text, degrees } => {
                    let zero = text.parse() == Ok(0.0f64);
                    match open.last_mut() {
                        Some((_, second @ None)) if zero => *second = Some((false, text)),
                        _ if zero && after && !out.all.is_empty() && marks.is_empty() => {
                            open.push(((false, text), None))
                        }
                        _ => {
                            out.give(&mut open, brackets);
                            let mark = marks.pop_front();
                            let depth = mark == Some(None);
                            let sign = mark.flatten();
                            out.all.push(Entry {
                                sign,
                                depth,
                                text,
                                degrees,
                                brackets,
                                parentheses,
                                seat: std::mem::take(&mut seat),
                                ..Entry::default()
                            });
                        }
                    }
                }
                Token::Number { sign: Sign::Joined, text, .. } if matches!(open.last(), Some((_, None))) => {
                    out.deviation(&mut open, (true, text));
                }
                Token::Number { sign: Sign::Joined, text, .. } => {
                    match out.all.last_mut().filter(|e| e.joined.is_none() && open.is_empty()) {
                        Some(e) => e.joined = Some(text),
                        None => out.unknown = true,
                    }
                }
                Token::Number { sign: Sign::Both, text, .. } => open.push(((true, text.clone()), Some((false, text)))),
                Token::Number { sign: Sign::Plus, text, .. } => out.deviation(&mut open, (false, text)),
                Token::Number { sign: Sign::Minus, text, .. } => out.deviation(&mut open, (true, text)),
                Token::Count => out.counts = true,
                Token::Size(s) => marks.push_back(Some(s)),
                Token::Symbol('↧') => marks.push_back(None),
                Token::Symbol('⌴' | '⌵') => seat = true,
                Token::Symbol('/') => {}
                Token::Symbol(c @ ('[' | ']')) => {
                    out.give(&mut open, brackets);
                    brackets = c == '[';
                }
                Token::Symbol(c @ ('(' | ')')) => parentheses = c == '(',
                Token::Symbol('"' | '″') if !out.all.is_empty() => {
                    out.all.iter_mut().rev().take(1).for_each(|e| e.unit = Some(Unit::Length(LengthUnit::In)));
                }
                Token::Symbol(_) => out.unknown = true,
                Token::Code(w) => {
                    let behind = last == Some('0') && open.is_empty() && is_fit(&w);
                    let at = out.all.len().checked_sub(1).filter(|_| behind);
                    if let Some(e) = at.and_then(|i| out.all.get_mut(i)) {
                        e.code = Some(w.clone());
                    }
                    out.codes.push((w, at));
                }
                Token::Word(w) => {
                    // `↧THRU`: the word stands for the depth.
                    if marks.back() == Some(&None) {
                        marks.pop_back();
                    }
                    let fits: Vec<String> = w.split('/').map(str::to_owned).collect();
                    let is_code = open.is_empty() && matches!(last, Some('0' | '/')) && fits.iter().all(|f| is_fit(f));
                    match (w.to_uppercase().trim_end_matches('.'), out.all.last_mut()) {
                        ("X", Some(_)) => {}
                        ("MM", Some(e)) => e.unit = Some(Unit::Length(LengthUnit::Mm)),
                        ("IN", Some(e)) => e.unit = Some(Unit::Length(LengthUnit::In)),
                        ("MAX", Some(e)) if e.side.is_none() => e.side = Some(true),
                        ("MIN", Some(e)) if e.side.is_none() => e.side = Some(false),
                        (_, Some(e)) if is_code => e.fit.extend(fits),
                        _ if is_fit(&w) => out.codes.push((w, None)),
                        _ => {
                            out.words.insert(w);
                        }
                    }
                }
            }
        }
        out.give(&mut open, brackets);
        out.unknown |= !marks.is_empty();
        out
    }
}

/// Degrees beside radians, which are a rounded number in the file.
const ANGLE_ROUNDING: f64 = 1e-4;

/// Whether the sign in front of an entry is that of this dimension.
fn has_sign(d: &Shown<'_>, e: &Entry) -> bool {
    match e.sign {
        None => true,
        Some("⌀") => d.kind == QifKind::Diameter,
        Some("S⌀") => d.kind == QifKind::SphericalDiameter,
        Some("SR") => d.kind == QifKind::SphericalRadius,
        Some(_) => d.kind == QifKind::Radius,
    }
}

/// Whether an entry, or with `next` the two as limits, is this dimension. `dual` is another unit
/// in which a drawing repeats a size, rounded.
fn is_entry(d: &Shown<'_>, e: &Entry, next: Option<&Entry>, dual: Option<Unit>) -> bool {
    let round =
        matches!(d.kind, QifKind::Diameter | QifKind::Radius | QifKind::SphericalDiameter | QifKind::SphericalRadius);
    let fit = d.fit.as_ref().map_or(e.fit.is_empty(), |f| e.fit.contains(f) || e.code.as_ref() == Some(f));
    if !has_sign(d, e) || (e.depth && round) || !fit || (e.parentheses && !d.reference) {
        return false;
    }
    if dual.is_none() && e.brackets && !d.basic {
        return false;
    }
    let unit = match (d.unit, e.degrees, e.unit) {
        (Unit::Length(_), true, _) | (Unit::Angle(_), _, Some(_)) => return false,
        (Unit::Angle(_), true, None) => Unit::Angle(AngleUnit::Deg),
        (own, false, given) => dual.or(given).unwrap_or(own),
    };
    let rounded = matches!((d.unit, unit), (Unit::Angle(AngleUnit::Rad), Unit::Angle(AngleUnit::Deg)));
    // A value and how far another may be from it.
    let read = |t: &str, coarse: bool| {
        si(t, unit).map(|(v, half)| {
            let slack = if coarse || dual.is_some() { half } else { 0.0 };
            (v, if rounded { slack.max(v.abs() * ANGLE_ROUNDING) } else { slack })
        })
    };
    let is = |a: Option<(f64, f64)>, b: f64| a.is_some_and(|(v, slack)| close(v, b, slack));
    let Some((value, slack)) = read(&e.text, true) else { return false };
    let exact = read(&e.text, false);
    let nominal = d.nominal.map(AuthoredQuantity::si);
    let at_nominal = nominal.is_some_and(|n| close(value, n, slack));
    let limits = match (d.as_limits, nominal, d.ends) {
        (true, _, ends) => ends,
        (false, Some(n), ends) => ends.map(|e| e.map(|e| n + e)),
        _ => [None; 2],
    };
    let both = |a: Option<(f64, f64)>, b: Option<(f64, f64)>| match limits {
        [Some(low), Some(up)] => (is(a, low) && is(b, up)) || (is(a, up) && is(b, low)),
        _ => false,
    };
    if let Some(next) = next {
        let bare = |e: &Entry| e.fit.is_empty() && e.deviations.is_none() && e.joined.is_none() && e.side.is_none();
        return bare(e)
            && bare(next)
            && (next.sign.is_none() || next.sign == e.sign)
            && !next.depth
            && both(exact, read(&next.text, false));
    }
    if let Some(max) = e.side {
        return match (d.ends, max) {
            ([None, Some(end)], true) | ([Some(end), None], false) => d.as_limits && is(exact, end),
            _ => false,
        };
    }
    let below = |t: &str| read(t, false).map(|(v, slack)| (-v, slack));
    if let Some(j) = &e.joined {
        let deviation = !d.as_limits && at_nominal && d.ends.iter().all(Option::is_some);
        let [low, up] = d.ends.map(|e| e.unwrap_or(0.0));
        return both(exact, read(j, false)) || (deviation && is(below(j), low) && up == 0.0);
    }
    let signed = |d: &Deviation| if d.0 { below(&d.1) } else { read(&d.1, false) };
    let pair = |(first, second): &Deviations| [signed(first), second.as_ref().map_or(Some((0.0, 0.0)), signed)];
    match (&e.deviations, d.as_limits, d.ends) {
        (None, _, [None, None]) => at_nominal,
        // A second size beside the first one can stand without its deviations.
        (None, false, _) if dual.is_some() => at_nominal,
        (Some(both_ways), false, [Some(a), Some(b)]) => {
            let [x, y] = pair(both_ways);
            at_nominal && ((is(x, a) && is(y, b)) || (is(x, b) && is(y, a)))
        }
        (Some(both_ways), true, _) => {
            let [x, y] = pair(both_ways).map(|x| x.map(|(v, s)| (v + value, s)));
            both(x, y)
        }
        _ => false,
    }
}

/// Whether a block is about an item of another kind that the callout is about, too.
fn elsewhere(graph: &PmiGraph, c: &PmiCallout, tag: &str) -> bool {
    let has = |k| of_kind(graph, c, k).next().is_some();
    match tag {
        "FCF" | "AAS" => has(PmiKind::Tolerance),
        "DIM" => has(PmiKind::Dimension),
        "DTM" => has(PmiKind::Datum) || has(PmiKind::DatumFeature),
        _ => false,
    }
}

/// Whether a word has the form of a fit: one or two letters and a grade of at most 18.
fn is_fit(word: &str) -> bool {
    let grade = word.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let letters = word.len().saturating_sub(grade.len());
    // `20x15` are two sizes.
    if word.starts_with(['x', 'X']) {
        return false;
    }
    let small = grade.bytes().all(|b| b.is_ascii_digit()) && grade.parse::<u8>().is_ok_and(|g| g <= 18);
    (1..=2).contains(&letters) && small
}

/// Compares the text of a callout with all dimensions it is about. `complete` says that none of
/// them is missing.
fn compare_dimensions(
    graph: &PmiGraph,
    c: &PmiCallout,
    dims: &[Shown<'_>],
    known: &Known,
    complete: bool,
    meter: &mut Meter,
) -> Result<Vec<Found>, PmiError> {
    let mut all = Vec::new();
    let mut more = false;
    for b in blocks(&raw(&c.text)) {
        match b.tag {
            Some(tag) if tag != "DIM" && elsewhere(graph, c, tag) => {}
            Some("TXT" | "NOTE") if known.has(&b.words(), meter)? => {}
            // The mark of all around says nothing about a size that the program knows.
            Some("AAS") => more = true,
            _ => all.extend(tokens(&b.words(), false)),
        }
    }
    // Sizes and their deviations are looked for among all that came before.
    let count = u64::try_from(all.len()).unwrap_or(u64::MAX);
    meter.step(count.saturating_mul(count))?;
    let read = Entries::of(all);
    for w in &read.words {
        more = more || !known.has(w, meter)?;
    }
    let tries = read.all.len().saturating_mul(dims.len()).saturating_mul(64);
    meter.step(u64::try_from(tries).unwrap_or(u64::MAX))?;
    let mut used: BTreeSet<usize> = BTreeSet::new();
    let alone = read.all.iter().all(|e| e.brackets);
    let mut there = Vec::new();
    // The entries that a dimension has for itself, and the dimensions that share all of theirs.
    let mut taken: BTreeSet<usize> = BTreeSet::new();
    let mut shares = Vec::new();
    // Codes that are the fit of a dimension: each has one, right behind its size. Any other is
    // a thread, or the fit of something that the data do not have.
    let mut fits: BTreeSet<usize> = BTreeSet::new();
    for d in dims {
        let own_code = read.codes.iter().enumerate().find(|(n, (w, at))| {
            let size = at.and_then(|i| read.all.get(i));
            d.fit.as_ref() == Some(w) && !fits.contains(n) && size.is_some_and(|e| is_entry(d, e, None, None))
        });
        fits.extend(own_code.map(|(n, _)| n));
        let mut any = false;
        let mut own = None;
        for (i, e) in read.all.iter().enumerate() {
            let next = i.saturating_add(1);
            if is_entry(d, e, None, None) {
                used.insert(i);
                any = true;
                own = own.or(Some(i).filter(|i| !taken.contains(i)));
            } else if read.all.get(next).is_some_and(|n| is_entry(d, e, Some(n), None)) {
                used.extend([i, next]);
                any = true;
                own = own.or(Some(i).filter(|i| !taken.contains(i)));
            } else if e.brackets && !alone {
                let other = match d.unit {
                    Unit::Length(LengthUnit::In) => LengthUnit::Mm,
                    _ => LengthUnit::In,
                };
                if is_entry(d, e, None, Some(Unit::Length(other))) {
                    used.insert(i);
                }
            }
        }
        taken.extend(own);
        shares.push(any && own.is_none());
        there.push(any);
    }
    for (n, (w, _)) in read.codes.iter().enumerate() {
        more = more || !(fits.contains(&n) || known.has(w, meter)?);
    }
    let left = read.all.len().saturating_sub(used.len());
    // Two dimensions of 20 beside `20 x 8`: one of them is not what the callout says. Beside `2X 20`
    // both are, and a depth or a counterbore that is left is another dimension.
    if complete && !read.counts && left > there.iter().filter(|t| !**t).count() {
        let rest = read.all.iter().enumerate().filter(|(i, e)| !used.contains(i) && !e.depth && !e.seat);
        let rest: Vec<&Entry> = rest.map(|(_, e)| e).collect();
        for ((there, shares), d) in there.iter_mut().zip(shares).zip(dims) {
            *there &= !(shares && rest.iter().any(|e| has_sign(d, e)));
        }
    }
    let missing = there.iter().filter(|t| !**t).count();
    // A size that is wrong for one dimension is not one too many as well.
    let more = complete && (more || read.unknown || left > missing);
    let of = |there: bool| Found { differs: !there && !read.all.is_empty(), more };
    Ok(there.into_iter().map(of).collect())
}

/// Compares every callout about a dimension.
pub(crate) fn dimensions(graph: &PmiGraph, out: &mut DimMapOut, meter: &mut Meter) -> Result<(), PmiError> {
    if graph.callouts.is_empty() {
        return Ok(());
    }
    let mut at: BTreeMap<u64, (u8, usize)> = BTreeMap::new();
    meter.charge(INDEX_COST.saturating_mul(u64::try_from(graph.items.len()).unwrap_or(u64::MAX)))?;
    at.extend(out.characteristics.iter().enumerate().map(|(i, m)| (m.entity, (0, i))));
    at.extend(out.basics.iter().enumerate().map(|(i, m)| (m.entity, (1, i))));
    at.extend(out.untoleranced.iter().enumerate().map(|(i, m)| (m.entity, (2, i))));
    for c in graph.callouts.iter().filter(|c| c.what == CalloutKind::Text) {
        let about: Vec<u64> = of_kind(graph, c, PmiKind::Dimension).collect();
        let places: Vec<(u8, usize)> = about.iter().filter_map(|n| at.get(n).copied()).collect();
        if places.is_empty() {
            continue;
        }
        let compared = afford(c, meter)?;
        let mut remarks: Vec<&Remark> = Vec::new();
        for p in &places {
            remarks.extend(
                match p {
                    (0, i) => out.characteristics.get(*i).map(|m| &m.remarks),
                    (1, i) => out.basics.get(*i).map(|m| &m.remarks),
                    (_, i) => out.untoleranced.get(*i).map(|m| &m.remarks),
                }
                .into_iter()
                .flatten(),
            );
        }
        let known = Known::of(remarks.into_iter(), meter)?;
        let dims: Vec<Shown<'_>> = places.iter().filter_map(|p| shown(out, *p)).collect();
        // One without any number, which has a doubt of its own.
        let all = dims.len() == places.len();
        let complete = all && places.len() == about.len();
        let found = if compared && all {
            compare_dimensions(graph, c, &dims, &known, complete, meter)?
        } else {
            vec![Found { differs: false, more: true }; places.len()]
        };
        let mut agrees = complete;
        for (p, f) in places.iter().zip(found) {
            agrees &= f == Found::default();
            if let Some((remarks, doubts)) = dim_remarks(out, *p).filter(|_| f != Found::default()) {
                remarks.push(remark(c));
                for (is, d) in [(f.differs, Doubt::DiffersFromCallout), (f.more, Doubt::CalloutSaysMore)] {
                    if is && !doubts.contains(&d) {
                        doubts.push(d);
                    }
                }
            }
        }
        if agrees {
            out.callouts.push(c.entity);
        }
    }
    Ok(())
}

// Datums.

/// Compares the labels that callouts give datums and their features.
pub(crate) fn datums(graph: &PmiGraph, out: &mut DatMapOut, meter: &mut Meter) -> Result<(), PmiError> {
    if graph.callouts.is_empty() {
        return Ok(());
    }
    let mut at: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (i, d) in out.datums.iter().enumerate() {
        for n in d.features.iter().map(|f| f.entity).chain([d.entity]) {
            meter.charge(INDEX_COST)?;
            at.entry(n).or_default().push(i);
        }
    }
    for c in graph.callouts.iter().filter(|c| c.what == CalloutKind::Text) {
        let places: BTreeSet<usize> = c.about.iter().filter_map(|n| at.get(n)).flatten().copied().collect();
        if places.is_empty() || !afford(c, meter)? {
            continue;
        }
        let blocks = blocks(&raw(&c.text));
        let mut agrees = true;
        for i in places {
            let Some(d) = out.datums.get_mut(i) else { continue };
            for b in &blocks {
                let first = b.rows.first().map(|r| plain(&r.join(" ")));
                let label = first.is_some_and(|f| f == d.label.as_str());
                // What stands below the label is told by `texts_left`.
                agrees &= b.rows.len() <= 1 || b.is_words();
                // The reader makes words beside a label a text of the feature.
                agrees &= label || b.is_words();
                if b.is("DTM") && !label {
                    d.remarks.push(remark(c));
                    if !d.doubts.contains(&DatumDoubt::DiffersFromCallout) {
                        d.doubts.push(DatumDoubt::DiffersFromCallout);
                    }
                }
            }
        }
        if agrees {
            out.callouts.push(c.entity);
        }
    }
    Ok(())
}

// Tolerances.

/// The kinds that a symbol stands for.
fn kinds(symbol: &str) -> Option<&'static [QifKind]> {
    Some(match symbol {
        "⌖" => &[QifKind::Position],
        "⌓" => &[QifKind::SurfaceProfile],
        "⌒" => &[QifKind::LineProfile],
        "⊥" | "⟂" | "⏊" => &[QifKind::Perpendicularity],
        "∥" | "⫽" | "//" => &[QifKind::Parallelism],
        "∠" => &[QifKind::Angularity],
        "▱" | "⏥" => &[QifKind::Flatness],
        "⏤" | "—" => &[QifKind::Straightness],
        "⌭" => &[QifKind::Cylindricity],
        "○" | "◯" | "〇" => &[QifKind::Circularity],
        "◎" => &[QifKind::Concentricity, QifKind::Coaxiality],
        "⌯" => &[QifKind::Symmetry],
        "↗" => &[QifKind::CircularRunout],
        "⌰" => &[QifKind::TotalRunout],
        _ => return None,
    })
}

fn material(c: char) -> Option<MaterialModifier> {
    match c {
        'Ⓜ' => Some(MaterialModifier::Maximum),
        'Ⓛ' => Some(MaterialModifier::Least),
        'Ⓢ' => Some(MaterialModifier::None),
        _ => None,
    }
}

/// The field of a value.
#[derive(Debug, Default)]
struct Cell {
    sign: Option<&'static str>,
    value: Option<String>,
    material: Option<MaterialModifier>,
    projected: Option<String>,
    displacement: Option<String>,
    free_state: bool,
    tangent: bool,
    statistical: bool,
    reciprocity: bool,
    common_zone: bool,
    not_convex: bool,
    max: Option<String>,
    unit_sign: bool,
    units: Vec<String>,
    unknown: bool,
}

fn cell(field: &str) -> Cell {
    let mut out = Cell::default();
    let mut per_unit = false;
    let mut slot = None;
    let mut last: Option<String> = None;
    for t in tokens(field, true) {
        match t {
            Token::Number { sign, text, degrees: false } => match (slot.take(), sign) {
                (Some('Ⓟ'), Sign::None) => out.projected = Some(text),
                (Some('Ⓤ'), Sign::None) => out.displacement = Some(text),
                (Some('Ⓤ'), Sign::Minus) => out.displacement = Some(format!("-{text}")),
                (_, Sign::None) if per_unit => out.units.push(text),
                (_, Sign::None) if out.value.is_none() => out.value = Some(text),
                // Only the word behind it says what it is.
                (_, Sign::None) if last.is_none() => last = Some(text),
                _ => out.unknown = true,
            },
            Token::Size("⌀") if per_unit => out.unit_sign = true,
            Token::Size(s) if out.sign.is_none() && out.value.is_none() => out.sign = Some(s),
            Token::Symbol('/') if !per_unit && out.value.is_some() => per_unit = true,
            Token::Symbol(c @ ('Ⓟ' | 'Ⓤ')) => slot = Some(c),
            Token::Symbol('Ⓕ') => out.free_state = true,
            Token::Symbol('Ⓣ') => out.tangent = true,
            Token::Symbol(c) if material(c).is_some() && out.material.is_none() => out.material = material(c),
            Token::Word(w) if w == "<ST>" => out.statistical = true,
            Token::Word(w) if w == "CZ" => out.common_zone = true,
            Token::Word(w) if w == "NC" => out.not_convex = true,
            Token::Word(w) if w.to_uppercase().trim_end_matches('.') == "MAX" && last.is_some() => {
                out.max = last.take()
            }
            Token::Symbol('Ⓡ') => out.reciprocity = true,
            Token::Word(w) if per_unit && matches!(w.as_str(), "x" | "X") => {}
            _ => out.unknown = true,
        }
    }
    out.unknown |= slot.is_some() || last.is_some();
    out
}

/// A datum of a box: its label and material condition. `None` if there is anything else.
fn datum_field(field: &str) -> Option<Vec<(String, MaterialModifier)>> {
    let one = |part: &str| {
        let part = part.trim();
        let end = part.find(|c: char| !c.is_ascii_uppercase()).unwrap_or(part.len());
        let (label, rest) = part.split_at_checked(end)?;
        let mut rest = rest.trim().chars();
        let m = rest.next().map_or(Some(MaterialModifier::None), material)?;
        (!label.is_empty() && rest.next().is_none()).then(|| (label.to_string(), m))
    };
    field.split(['-', '–']).map(one).collect()
}

fn member(m: &BoxMember) -> (String, MaterialModifier) {
    let of = |d: &DatumModifier| if let DatumModifier::Material(m) = d { Some(*m) } else { None };
    (m.label.as_str().to_string(), m.modifiers.iter().find_map(of).unwrap_or(MaterialModifier::None))
}

/// Whether the callout of a datum shows all its modifiers. It can have a sign for the material
/// condition only.
fn is_plain(m: &BoxMember) -> bool {
    m.modifiers.iter().all(|d| matches!(d, DatumModifier::Material(_)))
}

/// A row of a frame.
struct Row {
    kinds: Option<&'static [QifKind]>,
    cell: Cell,
    datums: Vec<Vec<(String, MaterialModifier)>>,
    unknown: bool,
}

fn rows(blocks: &[Block]) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    let mut symbol = None;
    for b in blocks.iter().filter(|b| b.is("FCF")) {
        for (i, r) in b.rows.iter().enumerate() {
            let mut fields = r.as_slice();
            let mut unknown = false;
            if let Some((first, rest)) = fields.split_first() {
                let known = kinds(first);
                // Only the first row has a field for the symbol in any case.
                if i == 0 || known.is_some() {
                    if !first.is_empty() {
                        symbol = known;
                        unknown = symbol.is_none();
                    }
                    fields = rest;
                }
            }
            let Some((value, datums)) = fields.split_first() else { continue };
            let all = datums.iter().filter(|f| !f.is_empty());
            let read: Vec<_> = all.clone().filter_map(|f| datum_field(f)).collect();
            let cell = cell(value);
            unknown |= cell.unknown || read.len() != all.count();
            out.push(Row { kinds: symbol, cell, datums: read, unknown });
        }
    }
    out
}

fn same_length(text: &Option<String>, l: Option<&Length>) -> bool {
    match (text, l) {
        (None, None) => true,
        (Some(t), Some(l)) => same(t, l.quantity()),
        _ => false,
    }
}

/// Whether a row shows this segment. What the row has beside it is not looked at here.
fn shows(row: &Row, t: &MappedTolerance, s: &MappedSegment, boxes: &[DatumBox]) -> bool {
    let c = &row.cell;
    let g = &s.segment;
    let sign = match &g.zone_shape {
        Some(ZoneShape::Diametrical(_)) => Some("⌀"),
        Some(ZoneShape::Spherical(_)) => Some("S⌀"),
        _ => None,
    };
    let (condition, reciprocity) = match g.material {
        Some(MaterialModifier::MaximumRpr) => (MaterialModifier::Maximum, true),
        Some(MaterialModifier::LeastRpr) => (MaterialModifier::Least, true),
        other => (other.unwrap_or(MaterialModifier::None), false),
    };
    let texts: Vec<&str> = c.units.iter().map(String::as_str).collect();
    let units = match (&g.per_unit, texts.as_slice()) {
        (None, []) => true,
        (Some(PerUnit::Length(z) | PerUnit::ArcLength(z)), [a]) => !c.unit_sign && same(a, z.length.quantity()),
        (Some(PerUnit::Area(z)), all) => match (&z.patch, all) {
            (Patch::Circle(d), [a]) => c.unit_sign && same(a, d.quantity()),
            (Patch::Rectangle(r), [a, b]) => same(a, r.length.quantity()) && same(b, r.width.quantity()),
            _ => false,
        },
        _ => false,
    };
    let displacement = match (&c.displacement, &s.displacement) {
        (None, None) => true,
        (Some(t), Some(d)) => match t.strip_prefix('-') {
            Some(t) => si(t, d.quantity.unit()).is_some_and(|(v, _)| close(-v, d.quantity.si(), 0.0)),
            None => same(t, &d.quantity),
        },
        _ => false,
    };
    let is = |a: Option<bool>| a == Some(true);
    row.kinds.is_none_or(|k| k.contains(&t.kind))
        && c.sign == sign
        && c.value.as_ref().is_some_and(|v| same(v, &s.value.quantity))
        && c.material.unwrap_or(MaterialModifier::None) == condition
        && c.reciprocity == reciprocity
        && c.common_zone == is(t.definition.common_zone)
        && c.not_convex == is(g.not_convex)
        && same_length(&c.max, g.max_tolerance.as_ref())
        && same_length(&c.projected, g.projected_zone.as_ref())
        && displacement
        && units
        && c.free_state == is(t.definition.free_state)
        && c.tangent == is(g.tangent_plane)
        && c.statistical == is(t.definition.statistical)
        && row.datums.len() == boxes.len()
        && boxes.iter().all(|b| b.reduced.is_none() && b.members.iter().all(is_plain))
        && row.datums.iter().zip(boxes).all(|(r, b)| *r == b.members.iter().map(member).collect::<Vec<_>>())
}

/// Whether what was read of a row with something unknown can be this segment.
fn can_be(row: &Row, t: &MappedTolerance, s: &MappedSegment) -> bool {
    row.kinds.is_none_or(|k| k.contains(&t.kind)) && row.cell.value.as_ref().is_none_or(|v| same(v, &s.value.quantity))
}

/// Compares a list of datums such as `A,B-C`.
fn lists(text: &str, boxes: &[DatumBox]) -> bool {
    let text = text.trim();
    let named: Vec<String> = if text.is_empty() || text.eq_ignore_ascii_case("none") {
        Vec::new()
    } else {
        text.split(',').map(|t| t.split_whitespace().collect()).collect()
    };
    let label = |b: &DatumBox| b.members.iter().map(|m| m.label.as_str()).collect::<Vec<_>>().join("-");
    named == boxes.iter().map(label).collect::<Vec<_>>()
}

fn boxes_of<'a>(s: &MappedSegment, boxes: &BTreeMap<u64, &'a [DatumBox]>) -> &'a [DatumBox] {
    s.system.and_then(|n| boxes.get(&n).copied()).unwrap_or_default()
}

/// The segments that callouts show.
#[derive(Default)]
struct Seen {
    /// By the entity number of the segment.
    segments: BTreeSet<u64>,
    /// By the place of the tolerance: a callout of its frame.
    frames: BTreeMap<usize, usize>,
    /// By the place of the tolerance: a callout with a row that no segment has.
    extra: BTreeMap<usize, usize>,
}

/// A part of a callout: the place of a tolerance, the tolerance, and one of its segments.
type Part<'a> = (usize, &'a MappedTolerance, &'a MappedSegment, &'a [DatumBox]);

fn compare_tolerances(
    graph: &PmiGraph,
    (place, c): (usize, &PmiCallout),
    parts: &[Part<'_>],
    boxes: &BTreeMap<u64, &[DatumBox]>,
    complete: bool,
    seen: &mut Seen,
    meter: &mut Meter,
) -> Result<Vec<Found>, PmiError> {
    let text = raw(&c.text);
    if c.what == CalloutKind::Datums {
        return Ok(parts.iter().map(|(.., b)| Found { differs: !lists(&text, b), more: false }).collect());
    }
    let blocks = blocks(&text);
    let rows = rows(&blocks);
    let known = Known::of(parts.iter().flat_map(|(_, t, ..)| &t.remarks), meter)?;
    let all_around = |t: &MappedTolerance, s: &MappedSegment| {
        matches!(s.segment.extent, Some(Extent::Known(ExtentValue::AllAround)))
            || t.remarks.iter().any(|r| r.what == "all_around")
    };
    let extent = |s: &MappedSegment| matches!(s.segment.extent, Some(Extent::Known(ExtentValue::AllAround)));
    let around = parts.iter().any(|(_, t, s, _)| all_around(t, s));
    let in_words = |b: &Block| b.is_words() && plain(&b.words()) == "ALL AROUND";
    let marked = blocks.iter().any(|b| b.is("AAS") || in_words(b));
    let mut more = marked && !around;
    for b in &blocks {
        let read = match b.tag {
            Some("FCF" | "AAS") => true,
            _ if in_words(b) => true,
            Some(tag) => elsewhere(graph, c, tag),
            None => false,
        };
        more = more || !(read || b.words().is_empty() || known.has(&b.words(), meter)?);
    }
    let mut used: BTreeSet<usize> = BTreeSet::new();
    let mut found = Vec::new();
    // The segments that this callout does not show.
    let mut missing: BTreeSet<u64> = BTreeSet::new();
    for (at, t, s, _) in parts {
        let shown = |s: &MappedSegment, b: &[DatumBox]| -> Vec<usize> {
            let is = |(i, r): (usize, &Row)| (!r.unknown && shows(r, t, s, b)).then_some(i);
            rows.iter().enumerate().filter_map(is).collect()
        };
        // An exporter can tie the callout of a composite frame to any of its segments. Whether all are
        // shown is known after the last callout.
        let mut ok = true;
        let mut any = false;
        let mut last = None;
        for s in &t.segments {
            let all = shown(s, boxes_of(s, boxes));
            if all.is_empty() {
                missing.insert(s.entity);
                continue;
            }
            any = true;
            seen.segments.insert(s.entity);
            // The rows have to be in the order of the segments.
            match all.iter().find(|i| last.is_none_or(|l| **i > l)) {
                Some(i) => last = Some(*i),
                None => ok = false,
            }
            used.extend(all);
        }
        if !rows.is_empty() {
            seen.frames.entry(*at).or_insert(place);
            ok &= marked || !t.segments.iter().any(extent);
        }
        ok &= any;
        // Something unknown in the only row that can be meant hides whether it is right.
        let unclear = !ok && rows.iter().any(|r| r.unknown && can_be(r, t, s));
        let unclear = unclear || rows.iter().any(|r| r.unknown && t.segments.iter().any(|s| can_be(r, t, s)));
        if unclear {
            seen.segments.extend(t.segments.iter().map(|s| s.entity));
        }
        found.push(Found { differs: !ok && !unclear && !rows.is_empty(), more: false });
    }
    let unknown = rows.iter().any(|r| r.unknown);
    // A row that is wrong for one tolerance is not one too many as well.
    let extra = rows.len().saturating_sub(used.len());
    let fine = found.iter().all(|f| !f.differs) && complete;
    let left = fine && extra > missing.len();
    if fine && extra > 0 && !left {
        seen.extra.extend(parts.iter().map(|(at, ..)| (*at, place)));
    }
    for f in &mut found {
        f.more = more || unknown || left;
    }
    Ok(found)
}

/// Compares every callout about a tolerance.
pub(crate) fn tolerances(
    graph: &PmiGraph,
    datums: &DatMapOut,
    out: &mut TolMapOut,
    meter: &mut Meter,
) -> Result<(), PmiError> {
    if graph.callouts.is_empty() {
        return Ok(());
    }
    let mut at: BTreeMap<u64, (usize, usize)> = BTreeMap::new();
    for (i, t) in out.tolerances.iter().enumerate() {
        for (k, s) in t.segments.iter().enumerate() {
            meter.charge(INDEX_COST)?;
            at.insert(s.entity, (i, k));
        }
    }
    let boxes: BTreeMap<u64, &[DatumBox]> = datums.systems.iter().map(|s| (s.entity, s.boxes.as_slice())).collect();
    let mut seen = Seen::default();
    for (place, c) in graph.callouts.iter().enumerate() {
        let about: Vec<u64> = of_kind(graph, c, PmiKind::Tolerance).collect();
        let places: Vec<(usize, usize)> = about.iter().filter_map(|n| at.get(n).copied()).collect();
        if places.is_empty() {
            continue;
        }
        let compared = afford(c, meter)?;
        let complete = places.len() == about.len();
        let found = {
            let part = |(i, k): &(usize, usize)| {
                let t = out.tolerances.get(*i)?;
                let s = t.segments.get(*k)?;
                Some((*i, t, s, boxes_of(s, &boxes)))
            };
            let parts: Vec<_> = places.iter().filter_map(part).collect();
            for (_, t, _, b) in &parts {
                let members = b.iter().map(|b| b.members.len()).fold(1usize, usize::saturating_add);
                // At most one row for two bytes of the text.
                let rows = u64::try_from(c.text.len().min(MAX_BYTES)).unwrap_or(u64::MAX);
                let tries = members.saturating_add(t.segments.len());
                meter.step(u64::try_from(tries).unwrap_or(u64::MAX).saturating_mul(rows))?;
            }
            if compared {
                compare_tolerances(graph, (place, c), &parts, &boxes, complete, &mut seen, meter)?
            } else {
                vec![Found { differs: false, more: true }; parts.len()]
            }
        };
        let mut agrees = complete;
        for ((i, _), f) in places.iter().zip(found) {
            agrees &= f == Found::default();
            let Some(t) = out.tolerances.get_mut(*i).filter(|_| f != Found::default()) else { continue };
            // The segments of one frame share the callout.
            if !t.remarks.iter().any(|r| r.what == REMARK && r.entity == c.entity) {
                t.remarks.push(remark(c));
            }
            t.doubts.extend(f.differs.then_some(ToleranceDoubt::DiffersFromCallout));
            t.doubts.extend(f.more.then_some(ToleranceDoubt::CalloutSaysMore));
        }
        if agrees {
            out.callouts.push(c.entity);
        }
    }
    // A segment that no callout of its frame shows, or a row too many when all are shown.
    for (i, frame) in seen.frames {
        let Some(t) = out.tolerances.get_mut(i) else { continue };
        let all = t.segments.iter().all(|s| seen.segments.contains(&s.entity));
        let (place, doubt) = match (all, seen.extra.get(&i)) {
            (true, None) => continue,
            (true, Some(extra)) => (*extra, ToleranceDoubt::CalloutSaysMore),
            (false, _) => (frame, ToleranceDoubt::DiffersFromCallout),
        };
        let Some(c) = graph.callouts.get(place).filter(|_| !t.doubts.contains(&doubt)) else { continue };
        t.doubts.push(doubt);
        if !t.remarks.iter().any(|r| r.what == REMARK && r.entity == c.entity) {
            meter.charge(TEXT_COST.saturating_mul(u64::try_from(c.text.len()).unwrap_or(u64::MAX)))?;
            t.remarks.push(remark(c));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(text: &str) -> Vec<(Sign, String)> {
        let one = |t| if let Token::Number { sign, text, .. } = t { Some((sign, text)) } else { None };
        tokens(text, false).into_iter().filter_map(one).collect()
    }

    #[test]
    fn numbers_and_their_signs() {
        let n = |s, t: &str| (s, t.to_string());
        assert_eq!(numbers("6X ⌀6.65±0.12"), [n(Sign::None, "6.65"), n(Sign::Both, "0.12")]);
        assert_eq!(
            numbers("⌀.250 +.003 -.000"),
            [n(Sign::None, ".250"), n(Sign::Plus, ".003"), n(Sign::Minus, ".000")]
        );
        assert_eq!(numbers("R.022-.012"), [n(Sign::None, ".022"), n(Sign::Joined, ".012")]);
        assert_eq!(numbers("R.012 - .022"), [n(Sign::None, ".012"), n(Sign::Joined, ".022")]);
        assert_eq!(numbers("+.003-.001"), [n(Sign::Plus, ".003"), n(Sign::Minus, ".001")]);
        assert_eq!(tokens("4X M12x1.75-6H", false), [Token::Count, Token::Code("M12x1.75-6H".into())]);
        assert_eq!(
            tokens("SR.5", false),
            [Token::Size("SR"), Token::Number { sign: Sign::None, text: ".5".into(), degrees: false }]
        );
    }

    #[test]
    fn blocks_and_rows() {
        let b = blocks("FCF\\w\\w2\\wD\\wG\\xTXT\\w2X SURFACES\\n0.2\\wD\\xTXT\\w2X SURFACES");
        assert_eq!(b.iter().map(|b| b.tag).collect::<Vec<_>>(), [Some("FCF"), Some("TXT"), Some("FCF"), Some("TXT")]);
        let r = rows(&b);
        assert_eq!(r.len(), 2);
        assert_eq!(r.iter().map(|r| r.cell.value.clone()).collect::<Vec<_>>(), [Some("2".into()), Some("0.2".into())]);
        assert_eq!(r.iter().map(|r| r.datums.len()).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(
            told("AAS\\w\\x\\nFCF\\w⏊\\w0.25\\wH\\x\\nTXT\\wEACH LINE\\nELEMENT"),
            "AAS\n⏊ 0.25 H\nEACH LINE\nELEMENT"
        );
    }

    #[test]
    fn the_raw_text_comes_back() {
        for t in ["a\\nb", "a\nb", "\\u{41}", "\\\\", "\u{200b}\\", "⌀1\\w\u{f055}"] {
            assert_eq!(raw(&StepText::new(t)), t);
        }
    }

    #[test]
    fn any_text_can_be_read() {
        let parts = "\\ \\w \\n \\u \\x \\xTXT\\w FCF\\w DIM\\w 1 0 . .5 X x R S ⌀ ± + - < > <ST> A B Ⓜ Ⓟ Ⓤ / ° ⌖ \u{a0} \n u{41} é";
        let parts: Vec<&str> = parts.split(' ').chain([" "]).collect();
        let mut seed = 7u64;
        for _ in 0..200_000 {
            let mut t = String::new();
            for _ in 0..12 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                t.push_str(parts[usize::try_from(seed >> 33).unwrap_or(0) % parts.len()]);
            }
            assert_eq!(raw(&StepText::new(&t)), t);
            rows(&blocks(&t));
            Entries::of(tokens(&told(&t), false));
        }
    }
}
