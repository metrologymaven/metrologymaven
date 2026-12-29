//! One line of text to requirements. A line that is not one of the known forms from its first
//! character on gives nothing and is a note. What is read is never completed by a guess: a missing
//! value stays missing, and text that is left over makes the callout `low`.

use super::model::{Datum, Dimension, Form, Frame, Modifier, Other, Reason, Requirement, Toleranced, Unit};
use super::token::{Gap, Number, Tok, Token};
use fid_gdt::chars::model::QifKind;
use fid_num::kdec::{cmp_dec, Decimal};
use std::cmp::Ordering;
use std::collections::BTreeSet;

/// Most datums in a frame (the limit of QIF).
const MAX_DATUMS: usize = 5;
/// Most requirements of one line. Each has a copy of the text.
const MAX_REQUIREMENTS: usize = 12;
/// Highest ISO 286 tolerance grade.
const MAX_GRADE: u32 = 18;
/// The fundamental deviations of ISO 286 in capitals, without `X`, which is more often a times sign.
const DEVIATIONS: [&str; 27] = [
    "A", "B", "C", "CD", "D", "E", "EF", "F", "FG", "G", "H", "J", "JS", "K", "M", "N", "P", "R", "S", "T", "U", "V",
    "Y", "Z", "ZA", "ZB", "ZC",
];
/// Words for the number of places.
const PLACES: [&str; 6] = ["PLACES", "PLCS", "PLS", "PL", "HOLES", "OFF"];
const DEEP: [&str; 3] = ["DEEP", "DP", "DEPTH"];
const TYPICAL: [&str; 2] = ["TYP", "TYPICAL"];
const REFERENCE: [&str; 2] = ["REF", "REFERENCE"];
const BASIC: [&str; 2] = ["BSC", "BASIC"];
const MAXIMUM: [&str; 2] = ["MAX", "MAXIMUM"];
const MINIMUM: [&str; 2] = ["MIN", "MINIMUM"];
const THREAD_WORDS: [&str; 12] =
    ["UNC", "UNF", "UNEF", "UNS", "UN", "UNJC", "UNJF", "NPT", "NPTF", "BSP", "BSPP", "BSPT"];
const TEXTURE_WORDS: [&str; 5] = ["RA", "RZ", "RQ", "RT", "RMAX"];

/// One requirement of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub requirement: Requirement,
    /// `None` if it is not written.
    pub count: Option<u32>,
    /// The unit written with the numbers.
    pub unit: Option<Unit>,
    /// The unit stands at the tolerance and not at the nominal.
    pub unit_after: bool,
    /// A number without a digit before its point.
    pub bare_point: bool,
    pub reasons: BTreeSet<Reason>,
}

struct Reader<'a> {
    tokens: &'a [Token],
    at: usize,
    reasons: BTreeSet<Reason>,
    unit: Option<Unit>,
    unit_after: bool,
    bare_point: bool,
}

fn exact(text: &str) -> Option<Decimal> {
    Decimal::parse(text.strip_prefix('+').unwrap_or(text)).ok()
}

fn order(a: &str, b: &str) -> Option<Ordering> {
    Some(cmp_dec(&exact(a)?, &exact(b)?))
}

/// Whether two numbers look like the limits of one dimension: written with as many decimals, and not
/// more than 10 % apart.
pub fn close_to(a: &Number, b: &Number) -> bool {
    let digits = |n: &Number| n.decimal.replace('.', "").parse::<u128>().ok();
    let (Some(x), Some(y)) = (digits(a), digits(b)) else { return false };
    a.decimals() == b.decimals() && x.abs_diff(y) <= x.max(y) / 10
}

/// Whether the first of two numbers is the larger one.
pub fn above(a: &Number, b: &Number) -> bool {
    order(&a.decimal, &b.decimal) == Some(Ordering::Greater)
}

/// Whether the first number in inches is the second in millimetres: they differ by less than one in
/// the last digit of each, and by at most 5 %.
pub fn is_inch_of(inch: &str, mm: &str) -> bool {
    const SCALE: usize = 12;
    // In units of 10^-12, with the size of the last digit.
    let read = |s: &str| -> Option<(u128, u128)> {
        let decimals = s.split_once('.').map_or(0, |(_, f)| f.len());
        let last = 10_u128.pow(u32::try_from(SCALE.checked_sub(decimals)?).ok()?);
        let digits = s.replace('.', "");
        (digits.len() <= SCALE).then(|| digits.parse::<u128>().ok()).flatten().map(|n| (n * last, last))
    };
    let (Some((inch, last_inch)), Some((mm, last_mm))) = (read(inch), read(mm)) else { return false };
    let off = (254 * inch).abs_diff(10 * mm);
    mm > 0 && off <= 254 * last_inch + 10 * last_mm && off * 2 <= mm
}

/// Whether a text that begins with a digit goes on with the dimension before it: `0/-0.021`,
/// `4 PLACES`, `12 DEEP`. Any other number is a dimension of its own.
pub fn goes_on(tokens: &[Token]) -> bool {
    let r = Reader { tokens, at: 0, reasons: BTreeSet::new(), unit: None, unit_after: false, bare_point: false };
    r.peek_number(0).is_some_and(Number::is_zero) || r.is_word(1, &PLACES) || r.is_depth_in_words()
}

/// Text that may belong to a callout next to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loose {
    /// A count, a tolerance, a fit, a depth, a value in brackets or a remark.
    Part,
    /// A number and nothing else.
    Number,
    /// What may be a row of a frame that has no symbol of its own.
    Row,
}

/// Whether this line may be a part of the callout next to it. What reads as a callout of its own is
/// none, unless it looks like a part.
pub fn loose(tokens: &[Token], reads: &[Read]) -> Option<Loose> {
    let r = Reader { tokens, at: 0, reasons: BTreeSet::new(), unit: None, unit_after: false, bare_point: false };
    let alone = |n: usize| tokens.len() == n;
    if reads.is_empty() {
        return r.is_remark().then_some(Loose::Part);
    }
    let zero = alone(1) && r.peek_number(0).is_some_and(Number::is_zero);
    let enclosed = matches!(r.peek(0), Some(Tok::Open | Tok::OpenBracket))
        && matches!(tokens.last().map(|t| &t.tok), Some(Tok::Close | Tok::CloseBracket));
    let lone_symbol = alone(1) && matches!(r.peek(0), Some(Tok::Symbol(_)));
    let depth = r.peek(0) == Some(&Tok::Depth) || r.is_depth_in_words();
    if zero || enclosed || lone_symbol || depth {
        return Some(Loose::Part);
    }
    let unit = matches!(r.peek(1), Some(Tok::Inch | Tok::Degree)) || r.is_word(1, &["MM", "IN"]);
    if r.peek_number(0).is_some() && (alone(1) || (alone(2) && unit)) {
        return Some(Loose::Number);
    }
    let dimension = reads.iter().any(|r| matches!(r.requirement, Requirement::Dimension(_)));
    let boxed = reads.iter().any(|r| r.reasons.contains(&Reason::DrawnBox));
    (dimension && (boxed || tokens.iter().any(|t| t.tok == Tok::Bar))).then_some(Loose::Row)
}

/// Reads a line. `boxed` is a line inside a drawn box.
pub fn read_line(tokens: &[Token], boxed: bool) -> Vec<Read> {
    let mut r = Reader { tokens, at: 0, reasons: BTreeSet::new(), unit: None, unit_after: false, bare_point: false };
    let count = r.count();
    if let Some(other) = r.recognised() {
        r.reasons.insert(Reason::DetailsInText);
        return vec![r.finish(Requirement::Other(other), count)];
    }
    if let Some(Tok::Symbol(symbol)) = r.peek(0) {
        let symbol = *symbol;
        r.at += 1;
        let frame = r.frame(symbol);
        return vec![r.finish(Requirement::Frame(frame), count)];
    }
    let mut out: Vec<Read> = Vec::new();
    let mut count = count;
    while r.at < tokens.len() {
        // After the first, only what clearly starts another requirement of the same feature.
        let full = out.len() == MAX_REQUIREMENTS;
        let starts =
            !full && (out.is_empty() || matches!(r.peek(0), Some(Tok::Depth | Tok::Feature)) || r.is_depth_in_words());
        let item = if starts { r.item(boxed, &mut count) } else { None };
        match item {
            Some(d) => {
                let read = r.finish(Requirement::Dimension(d), None);
                out.push(read);
            }
            None => {
                let Some(last) = out.last_mut() else { return Vec::new() };
                last.reasons.insert(Reason::UnparsedText);
                break;
            }
        }
    }
    // A bare number that goes on with words is not a dimension: `3 REMOVE ALL BURRS`, `1:1`. With a
    // `±` it is one whose tolerance cannot be read.
    let tolerance_lost = matches!(r.peek(0), Some(Tok::PlusMinus | Tok::Plus));
    let words_after_a_number = out.first().is_some_and(|first| {
        let bare = matches!(&first.requirement, Requirement::Dimension(d)
            if d.form == Form::Linear && d.toleranced == Toleranced::None && first.unit.is_none());
        bare && r.at < tokens.len()
            && count.is_none()
            && !tolerance_lost
            && first.reasons.contains(&Reason::UnparsedText)
    });
    if words_after_a_number {
        return Vec::new();
    }
    for read in &mut out {
        read.count = count;
    }
    out
}

impl<'a> Reader<'a> {
    /// A short text that says something about a dimension or a frame, such as `4 PLACES`, `+0.1`,
    /// `(H7)` or `TYP`. `SECTION A-A`, `SCALE 2:1` and the letter of a datum say nothing about it.
    fn is_remark(&self) -> bool {
        const MOST_TOKENS: usize = 10;
        const MOST_WORDS: usize = 2;
        let has = |f: fn(&Tok) -> bool| self.tokens.iter().any(|t| f(&t.tok));
        if (0..self.tokens.len()).any(|i| self.is_word(i, &["SCALE"])) {
            return false;
        }
        if self.says_a_part() {
            return true;
        }
        let words = self.tokens.iter().filter(|t| matches!(&t.tok, Tok::Word(w) if w.chars().count() > 1));
        if self.tokens.len() > MOST_TOKENS || words.count() > MOST_WORDS {
            return false;
        }
        let at = usize::from(matches!(self.peek(0), Some(Tok::Open | Tok::OpenBracket)));
        if [TYPICAL, REFERENCE, BASIC, MAXIMUM, MINIMUM].iter().any(|w| self.is_word(at, w)) {
            return true;
        }
        let other_word = matches!(self.peek(at), Some(Tok::Word(w)) if w.chars().count() > 1);
        if other_word && self.fit_class(at).is_none() {
            return false;
        }
        // `2:1` is a scale.
        let unknown = has(|t| *t == Tok::Unknown);
        has(|t| matches!(t, Tok::Modifier(_)))
            || if unknown { has(|t| matches!(t, Tok::Word(_))) } else { has(|t| matches!(t, Tok::Number(_))) }
    }

    /// Whether a count, a deviation, a depth or `TYP` is anywhere in the text, however long it is:
    /// `THRU 4 PLACES`, `4 HOLES EQUALLY SPACED`, `+0.1 AFTER PLATING`.
    fn says_a_part(&self) -> bool {
        let number = self.tokens.iter().any(|t| matches!(t.tok, Tok::Number(_)));
        (0..self.tokens.len()).any(|i| {
            let apart = i == 0 || self.token(i).is_some_and(|t| t.gap != Gap::None);
            let signed = apart
                && matches!(self.peek(i), Some(Tok::Plus | Tok::Minus))
                && self.token(i + 1).is_some_and(|t| t.gap == Gap::None && matches!(t.tok, Tok::Number(_)));
            let count = self.peek_number(i).is_some() && (self.is_times(i + 1) || self.is_word(i + 1, &PLACES));
            let about_a_number = self.is_word(i, &DEEP) || self.is_word(i, &["QTY", "EQ", "EQUALLY"]);
            self.peek(i) == Some(&Tok::PlusMinus)
                || signed
                || count
                || self.is_word(i, &TYPICAL)
                || (number && about_a_number)
        })
    }

    fn token(&self, ahead: usize) -> Option<&'a Token> {
        self.tokens.get(self.at + ahead)
    }

    fn peek(&self, ahead: usize) -> Option<&'a Tok> {
        self.token(ahead).map(|t| &t.tok)
    }

    fn eat(&mut self, tok: &Tok) -> bool {
        let found = self.peek(0) == Some(tok);
        self.at += usize::from(found);
        found
    }

    fn word(&self, ahead: usize) -> Option<String> {
        self.token(ahead).and_then(Token::word)
    }

    fn is_word(&self, ahead: usize, words: &[&str]) -> bool {
        self.word(ahead).is_some_and(|w| words.contains(&w.as_str()))
    }

    fn eat_word(&mut self, words: &[&str]) -> bool {
        let found = self.is_word(0, words);
        self.at += usize::from(found);
        found
    }

    /// `TYP` or `(TYP)`.
    fn eat_remark(&mut self, words: &[&str]) -> bool {
        if self.peek(0) == Some(&Tok::Open) && self.is_word(1, words) && self.peek(2) == Some(&Tok::Close) {
            self.at += 3;
            return true;
        }
        self.eat_word(words)
    }

    /// `4 PLACES`, `(4 PLACES)` or `(4X)`, and how many tokens it has.
    fn places(&self) -> Option<(u32, usize)> {
        let open = usize::from(self.peek(0) == Some(&Tok::Open));
        let n = self.peek_number(open)?.count()?;
        let found = self.is_word(open + 1, &PLACES) || (open == 1 && self.is_times(2));
        (found && (open == 0 || self.peek(3) == Some(&Tok::Close))).then_some((n, 2 + 2 * open))
    }

    fn peek_number(&self, ahead: usize) -> Option<&'a Number> {
        match self.peek(ahead) {
            Some(Tok::Number(n)) => Some(n),
            _ => None,
        }
    }

    fn is_times(&self, ahead: usize) -> bool {
        self.peek(ahead) == Some(&Tok::Times) || self.is_word(ahead, &["X"])
    }

    /// Takes a number and notes how it is written.
    fn number(&mut self) -> Option<&'a Number> {
        let n = self.peek_number(0)?;
        self.at += 1;
        self.bare_point |= n.bare_point;
        if n.comma {
            self.reasons.insert(if n.decimals() == 3 { Reason::AmbiguousNumber } else { Reason::DecimalComma });
        }
        Some(n)
    }

    /// Hands out what was found since the last call.
    fn finish(&mut self, requirement: Requirement, count: Option<u32>) -> Read {
        Read {
            requirement,
            count,
            unit: self.unit.take(),
            unit_after: std::mem::take(&mut self.unit_after),
            bare_point: std::mem::take(&mut self.bare_point),
            reasons: std::mem::take(&mut self.reasons),
        }
    }

    /// `4X` or `(4X)` before something else. `2x45°` is a chamfer and `10x20` a size of two
    /// numbers, so what follows decides.
    fn count(&mut self) -> Option<u32> {
        if self.peek(0) == Some(&Tok::Open) && self.is_times(2) && self.peek(3) == Some(&Tok::Close) {
            let n = self.peek_number(1)?.count()?;
            self.at += 4;
            return Some(n);
        }
        let n = self.peek_number(0)?.count()?;
        if !self.is_times(1) {
            return None;
        }
        let tight_before = self.token(1)?.gap == Gap::None;
        let tight_after = self.token(2)?.gap == Gap::None;
        if let Some(next) = self.peek_number(2) {
            let capital = matches!(self.peek(1), Some(Tok::Word(w)) if w == "X");
            let angle = self.peek(3) == Some(&Tok::Degree);
            match (tight_before, tight_after) {
                // `2X 45°` are two angles, `2x 45°` is rather a chamfer.
                (true, false) if !capital && angle => {
                    self.reasons.insert(Reason::AmbiguousCount);
                }
                (true, false) => {}
                (true, true) if capital && angle => {
                    self.reasons.insert(Reason::AmbiguousCount);
                    return None;
                }
                (true, true) if next.has_point() && (capital || self.peek(3) == Some(&Tok::PlusMinus)) => {
                    self.reasons.insert(Reason::AmbiguousCount);
                }
                _ => return None,
            }
        }
        self.at += 2;
        Some(n)
    }

    /// A thread or a surface texture, whatever else the line says about it.
    fn recognised(&self) -> Option<Other> {
        let tight = self.token(1).is_some_and(|t| t.gap == Gap::None);
        if self.is_word(0, &TEXTURE_WORDS) && self.peek_number(1).is_some() {
            return Some(Other::SurfaceTexture);
        }
        let metric = matches!(self.peek(0), Some(Tok::Word(w)) if w == "M") && tight && self.peek_number(1).is_some();
        let starts = matches!(self.peek(0), Some(Tok::Number(_) | Tok::Unknown));
        let rest = self.tokens.get(self.at..).unwrap_or(&[]);
        let named = rest.iter().any(|t| t.word().is_some_and(|w| THREAD_WORDS.contains(&w.as_str())));
        (metric || (starts && named)).then_some(Other::Thread)
    }

    /// `12 DEEP` after another dimension.
    fn is_depth_in_words(&self) -> bool {
        self.peek_number(0).is_some()
            && (self.is_word(1, &DEEP) || (self.is_word(1, &["MM", "IN"]) && self.is_word(2, &DEEP)))
    }

    /// A unit after a number. Degrees make a linear dimension an angle.
    fn unit_of(&mut self, form: &mut Form) {
        let unit = match self.peek(0) {
            Some(Tok::Degree) => Unit::Deg,
            Some(Tok::Inch) => Unit::Inch,
            Some(Tok::Word(w)) => match w.as_str() {
                "mm" | "MM" => Unit::Mm,
                "in" | "IN" | "inch" | "INCH" => Unit::Inch,
                "µm" | "μm" | "um" => Unit::Um,
                _ => return,
            },
            _ => return,
        };
        if unit == Unit::Deg {
            if *form == Form::Linear {
                *form = Form::Angle;
            }
            if *form != Form::Angle {
                return;
            }
        }
        if self.unit.is_some_and(|u| u != unit) {
            self.reasons.insert(Reason::UnitConflict);
        }
        // Of two units the first stays; the callout is `low` then.
        self.unit.get_or_insert(unit);
        self.at += 1;
    }

    /// What stands before the number.
    fn form(&mut self) -> Form {
        let number_next = self.peek_number(1).is_some();
        let (form, take) = match self.peek(0) {
            Some(Tok::Diameter) => (Form::Diameter, 1),
            Some(Tok::Square) => (Form::Square, 1),
            Some(Tok::Depth) => (Form::Depth, 1),
            Some(Tok::Word(w)) => match w.as_str() {
                "S" if self.peek(1) == Some(&Tok::Diameter) => (Form::SphericalDiameter, 2),
                "R" if number_next => (Form::Radius, 1),
                "SR" if number_next => (Form::SphericalRadius, 1),
                "CR" if number_next => (Form::ControlledRadius, 1),
                "C" if number_next => (Form::Chamfer, 1),
                _ => (Form::Linear, 0),
            },
            _ => (Form::Linear, 0),
        };
        self.at += take;
        form
    }

    fn item(&mut self, boxed: bool, count: &mut Option<u32>) -> Option<Dimension> {
        while self.eat(&Tok::Feature) || self.eat_word(&["CBORE", "CSK"]) {
            self.reasons.insert(Reason::FeatureSymbol);
        }
        let enclosed = match self.peek(0) {
            Some(Tok::Open) => Some((Tok::Close, Toleranced::Reference)),
            Some(Tok::OpenBracket) => Some((Tok::CloseBracket, Toleranced::Basic)),
            _ => None,
        };
        let enclosed_number = enclosed.is_some();
        self.at += usize::from(enclosed_number);
        let mut form = self.form();
        let prefixed = form != Form::Linear;
        let nominal = self.number()?;
        if form == Form::Chamfer && !nominal.has_point() {
            // `C2` may also be a zone.
            self.reasons.insert(Reason::AmbiguousLetter);
        }
        self.unit_of(&mut form);
        if form == Form::Linear && self.eat_word(&["DIA"]) {
            form = Form::Diameter;
        }
        if form == Form::Linear && self.eat_word(&DEEP) {
            form = Form::Depth;
        }
        let mut d = Dimension {
            chamfer_angle: (form == Form::Chamfer).then(|| "45".to_string()),
            form,
            toleranced: Toleranced::None,
            nominal: Some(nominal.decimal.clone()),
            upper: None,
            lower: None,
            fit: None,
        };
        if let Some((close, toleranced)) = enclosed {
            if !self.eat(&close) {
                return None;
            }
            d.toleranced = toleranced;
        } else {
            let at_nominal = self.unit.is_some();
            self.tolerance(nominal, prefixed, &mut d);
            self.unit_after = !at_nominal && self.unit.is_some();
            if self.unit_after && self.unit == Some(Unit::Um) {
                // `12.0 ±50 µm`: the nominal is hardly in micrometres.
                self.reasons.insert(Reason::UnitConflict);
            }
            if d.form == Form::Linear
                && self.is_times(0)
                && self.peek(2) == Some(&Tok::Degree)
                && let Some(angle) = self.peek_number(1)
            {
                self.at += 3;
                d.form = Form::Chamfer;
                d.chamfer_angle = Some(angle.decimal.clone());
            }
        }
        self.remarks(&mut d, count);
        if boxed {
            match d.toleranced {
                Toleranced::None => {
                    d.toleranced = Toleranced::Basic;
                    self.reasons.insert(Reason::DrawnBox);
                }
                Toleranced::Basic => {}
                _ => {
                    self.reasons.insert(Reason::BoxedTolerance);
                }
            }
        }
        let alone = !prefixed && d.form == Form::Linear && self.unit.is_none() && count.is_none();
        let bare = alone && !nominal.has_point();
        if d.toleranced == Toleranced::None && !self.reasons.contains(&Reason::AmbiguousTolerance) {
            self.reasons.insert(if bare { Reason::BareInteger } else { Reason::MissingTolerance });
        } else if bare && (enclosed_number || self.reasons.contains(&Reason::DrawnBox)) {
            // `[3]` may be a basic dimension or the number of a note.
            self.reasons.insert(Reason::BareInteger);
        }
        Some(d)
    }

    /// What may follow a dimension without changing it.
    fn remarks(&mut self, d: &mut Dimension, count: &mut Option<u32>) {
        loop {
            if self.eat_word(&["THRU", "THROUGH"]) {
                self.eat_word(&["ALL"]);
            } else if self.eat_remark(&TYPICAL) {
                self.reasons.insert(Reason::Typical);
            } else if d.toleranced == Toleranced::None && self.eat_remark(&REFERENCE) {
                d.toleranced = Toleranced::Reference;
            } else if d.toleranced == Toleranced::None && self.eat_remark(&BASIC) {
                d.toleranced = Toleranced::Basic;
            } else if let (None, Some((n, taken))) = (*count, self.places()) {
                *count = Some(n);
                self.at += taken;
            } else if !self.dual(d) {
                return;
            }
        }
    }

    /// `[0.472]` or `(0.472 in)` after a dimension. Which of the two values is in which unit follows
    /// from the values; if they are not the same length, the second is not the first in another unit.
    fn dual(&mut self, d: &Dimension) -> bool {
        let close = match self.peek(0) {
            Some(Tok::OpenBracket) => Tok::CloseBracket,
            Some(Tok::Open) => Tok::Close,
            _ => return false,
        };
        let has_unit = matches!(self.peek(2), Some(Tok::Inch)) || self.is_word(2, &["MM", "IN", "INCH"]);
        let end = if has_unit { 3 } else { 2 };
        let (Some(second), true) = (self.peek_number(1), self.peek(end) == Some(&close)) else { return false };
        self.at += end + 1;
        let first = d.length().unwrap_or_default();
        let unit = if is_inch_of(&second.decimal, first) {
            Unit::Mm
        } else if is_inch_of(first, &second.decimal) {
            Unit::Inch
        } else {
            self.reasons.insert(Reason::UnparsedText);
            return true;
        };
        self.reasons.insert(Reason::DualDimension);
        if self.unit.is_some_and(|u| u != unit) {
            self.reasons.insert(Reason::UnitConflict);
        }
        self.unit.get_or_insert(unit);
        true
    }

    /// The sign and number of a deviation such as `+0.05`, or `0` where a sign may be left out.
    fn deviation(&mut self, bare_zero: bool, form: &mut Form) -> Option<String> {
        let sign = match self.peek(0) {
            Some(Tok::Plus) => "+",
            Some(Tok::Minus) => "-",
            Some(Tok::Number(n)) if bare_zero && n.is_zero() => "",
            _ => return None,
        };
        let ahead = usize::from(!sign.is_empty());
        if ahead == 1 && (self.token(1)?.gap != Gap::None || self.peek_number(1).is_none()) {
            return None;
        }
        self.at += ahead;
        let n = self.number()?;
        self.unit_of(form);
        Some(format!("{sign}{}", n.decimal))
    }

    /// The limits after a nominal, if there are any.
    fn tolerance(&mut self, nominal: &Number, prefixed: bool, d: &mut Dimension) {
        if self.peek(0) == Some(&Tok::PlusMinus) && self.peek_number(1).is_some() {
            self.at += 1;
            if let Some(n) = self.number() {
                d.toleranced = Toleranced::Deviations;
                d.upper = Some(format!("+{}", n.decimal));
                d.lower = Some(format!("-{}", n.decimal));
                self.unit_of(&mut d.form);
            }
            return;
        }
        if self.fit(nominal, d) || self.limits(nominal, prefixed, d) {
            return;
        }
        if self.is_word(0, &MAXIMUM) || self.is_word(0, &MINIMUM) {
            let n = d.nominal.take();
            d.toleranced = Toleranced::Limits;
            if self.is_word(0, &MAXIMUM) {
                d.upper = n;
            } else {
                d.lower = n;
            }
            self.at += 1;
            return;
        }
        let zero_first = self.peek_number(0).is_some_and(Number::is_zero)
            && match self.peek(1) {
                Some(Tok::Slash) => matches!(self.peek(2), Some(Tok::Minus)),
                next => matches!(next, Some(Tok::Minus)),
            };
        let signed = match (self.peek(0), self.token(1).map(|t| t.gap)) {
            (Some(Tok::Plus), _) => true,
            // `12-0.05` is not `12 -0.05`.
            (Some(Tok::Minus), Some(Gap::None)) => self.token(0).is_some_and(|t| t.gap != Gap::None),
            _ => false,
        };
        if !signed && !zero_first {
            return;
        }
        let first_is_plus = self.peek(0) == Some(&Tok::Plus);
        let Some(first) = self.deviation(zero_first, &mut d.form) else { return };
        d.toleranced = Toleranced::Deviations;
        let before = self.at;
        self.eat(&Tok::Slash);
        match self.deviation(true, &mut d.form) {
            Some(second) => {
                if order(&first, &second) != Some(Ordering::Greater) {
                    self.reasons.insert(Reason::AmbiguousTolerance);
                }
                (d.upper, d.lower) = (Some(first), Some(second));
            }
            None => {
                self.at = before;
                self.reasons.insert(Reason::AmbiguousTolerance);
                if first_is_plus {
                    d.upper = Some(first);
                } else {
                    d.lower = Some(first);
                }
            }
        }
    }

    /// `11.985 - 12.015` or `12.015 / 11.985`.
    fn limits(&mut self, nominal: &Number, prefixed: bool, d: &mut Dimension) -> bool {
        let (Some(mark), Some(after), Some(other)) = (self.token(0), self.token(1), self.peek_number(1)) else {
            return false;
        };
        let points = nominal.has_point() && other.has_point();
        let range = match mark.tok {
            // A minus with space on one side only is a sign.
            Tok::Minus if (mark.gap == Gap::None) == (after.gap == Gap::None) => points || prefixed,
            // `1/4` is a fraction.
            Tok::Slash => points,
            _ => false,
        };
        if !range {
            return false;
        }
        let dash = mark.tok == Tok::Minus;
        self.at += 1;
        let Some(second) = self.number() else { return false };
        self.unit_of(&mut d.form);
        match order(&nominal.decimal, &second.decimal) {
            Some(Ordering::Less) => {
                d.upper = Some(second.decimal.clone());
                d.lower = d.nominal.take();
            }
            Some(Ordering::Greater) if !dash => {
                d.lower = Some(second.decimal.clone());
                d.upper = d.nominal.take();
            }
            // `12.00 - 0.05`: a range or a deviation?
            _ => {
                self.reasons.insert(Reason::AmbiguousTolerance);
                return true;
            }
        }
        d.toleranced = Toleranced::Limits;
        // Two values far apart, or written differently, may be two units, a ratio or a part number.
        if !close_to(nominal, second) {
            self.reasons.insert(Reason::AmbiguousTolerance);
        }
        true
    }

    /// A tolerance class of ISO 286 such as `H7`: its letters and its grade.
    fn fit_class(&self, ahead: usize) -> Option<(&'a str, u32)> {
        let Some(Tok::Word(w)) = self.peek(ahead) else { return None };
        let one_case = w.bytes().all(|b| b.is_ascii_uppercase()) || w.bytes().all(|b| b.is_ascii_lowercase());
        let grade = self.token(ahead + 1).filter(|t| t.gap == Gap::None)?;
        let Tok::Number(n) = &grade.tok else { return None };
        let known = DEVIATIONS.contains(&w.to_ascii_uppercase().as_str());
        let grade = (!n.decimal.starts_with('0')).then(|| n.decimal.parse().ok()).flatten()?;
        (one_case && known && grade <= MAX_GRADE).then_some((w, grade))
    }

    /// `H7` or `H7/g6`.
    fn fit(&mut self, nominal: &Number, d: &mut Dimension) -> bool {
        let Some((letters, grade)) = self.fit_class(0) else { return false };
        let pair = if self.peek(2) == Some(&Tok::Slash) { self.fit_class(3) } else { None };
        let hole = |l: &str| l.bytes().all(|b| b.is_ascii_uppercase());
        let pair = pair.filter(|(shaft, _)| hole(letters) && !hole(shaft));
        let capital = hole(letters);
        let round = matches!(d.form, Form::Diameter | Form::SphericalDiameter | Form::Square);
        if !round && pair.is_none() {
            // `6061 T6` is a material, `1.5 m2` an area.
            let material = letters == "T" && nominal.decimal.len() == 4 && !nominal.has_point();
            if material || (letters == "m" && grade < 4) {
                return false;
            }
        }
        // `25.0 R5`, `10.0 C2` and `Ø5.0 M6` are more often two callouts, `25 A4` is a steel or a format
        // and `5 B2` may be a zone.
        let usual = match letters {
            _ if grade < 5 => false,
            _ if !capital => true,
            // Keys and slots have these.
            "H" | "J" | "JS" | "N" | "P" => true,
            "A" | "B" | "C" => round && grade >= 9,
            "M" | "R" => round && grade == 7,
            _ => round,
        };
        if !usual && pair.is_none() {
            self.at += 2;
            self.reasons.insert(Reason::AmbiguousLetter);
            return true;
        }
        self.at += 2;
        let mut fit = format!("{letters}{grade}");
        if let Some((shaft, grade)) = pair {
            self.at += 3;
            fit = format!("{fit}/{shaft}{grade}");
        }
        d.toleranced = Toleranced::Fit;
        d.fit = Some(fit);
        true
    }

    /// The modifiers after a tolerance or a datum. The letters M and L count only where drawn
    /// compartments show that they cannot be datums.
    fn modifiers(&mut self) -> Vec<Modifier> {
        let bars = self.tokens.iter().any(|t| t.tok == Tok::Bar);
        let mut out = Vec::new();
        loop {
            if let Some(Tok::Modifier(m)) = self.peek(0) {
                out.push(*m);
                self.at += 1;
                continue;
            }
            let enclosed = self.peek(0) == Some(&Tok::Open) && self.peek(2) == Some(&Tok::Close);
            let letter = match self.peek(usize::from(enclosed)) {
                Some(Tok::Word(w)) if w == "M" => Modifier::Maximum,
                Some(Tok::Word(w)) if w == "L" => Modifier::Least,
                _ => return out,
            };
            if enclosed || bars {
                self.reasons.insert(Reason::PlainLetterModifier);
                out.push(letter);
            } else {
                self.reasons.insert(Reason::AmbiguousLetter);
            }
            self.at += if enclosed { 3 } else { 1 };
        }
    }

    fn datum(&mut self) -> Option<Datum> {
        // Two letters only if they are the same, as in `AA`: `CZ`, `MD` or `TO` is no datum.
        let label = |t: Option<&Tok>| match t {
            Some(Tok::Word(w)) if w.bytes().all(|b| b.is_ascii_uppercase()) => match w.as_bytes() {
                [_] => Some(w.clone()),
                [a, b] if a == b => Some(w.clone()),
                _ => None,
            },
            _ => None,
        };
        let mut text = label(self.peek(0))?;
        self.at += 1;
        while self.peek(0) == Some(&Tok::Minus) {
            let Some(next) = label(self.peek(1)) else { break };
            text = format!("{text}-{next}");
            self.at += 2;
            if text.len() > 16 {
                return None;
            }
        }
        Some(Datum { label: text, modifiers: self.modifiers() })
    }

    /// What follows the tolerance. Where the lines between the compartments are known, there is one
    /// datum in each, and what else is in the compartment of the tolerance is none.
    fn datums(&mut self, after_tolerance: bool) -> Vec<Datum> {
        let rest = self.tokens.get(self.at..).unwrap_or(&[]);
        let bars = rest.iter().any(|t| t.tok == Tok::Bar);
        let mut datums: Vec<Datum> = Vec::new();
        if self.at >= self.tokens.len() {
            return datums;
        }
        // `⌖ 0.1 S A`: a datum S, or the letter for a symbol in a circle?
        if !bars && rest.len() > 1 && self.is_word(0, &["S", "P", "F", "T", "U", "E", "R"]) {
            self.reasons.insert(Reason::AmbiguousLetter);
        }
        let whole = self.tokens.iter().any(|t| t.tok == Tok::Bar);
        if after_tolerance && whole && self.peek(0) != Some(&Tok::Bar) {
            self.reasons.insert(Reason::UnparsedText);
            self.skip_compartment();
        }
        loop {
            self.bars();
            if self.at >= self.tokens.len() {
                return datums;
            }
            match self.datum() {
                Some(d) if datums.len() < MAX_DATUMS => datums.push(d),
                _ => {
                    self.reasons.insert(Reason::UnparsedText);
                    return datums;
                }
            }
            if bars && self.at < self.tokens.len() && self.peek(0) != Some(&Tok::Bar) {
                self.reasons.insert(Reason::UnparsedText);
                self.skip_compartment();
            }
        }
    }

    fn skip_compartment(&mut self) {
        while self.peek(0).is_some_and(|t| *t != Tok::Bar) {
            self.at += 1;
        }
    }

    /// The end of a compartment. One with nothing in it has something that could not be read.
    fn bars(&mut self) {
        let mut found = 0;
        while self.eat(&Tok::Bar) {
            found += 1;
        }
        if found > 1 {
            self.reasons.insert(Reason::UnparsedText);
        }
    }

    fn frame(&mut self, symbol: QifKind) -> Frame {
        self.bars();
        let zone = match (self.peek(0), self.peek(1)) {
            (Some(Tok::Diameter), _) => Some(Form::Diameter),
            (Some(Tok::Word(w)), Some(Tok::Diameter)) if w == "S" => Some(Form::SphericalDiameter),
            _ => None,
        };
        self.at += match zone {
            None => 0,
            Some(Form::Diameter) => 1,
            Some(_) => 2,
        };
        let tolerance = self.number().map(|n| n.decimal.clone());
        if tolerance.is_none() {
            self.reasons.insert(Reason::MissingValue);
        }
        self.unit_of(&mut Form::Diameter);
        let modifiers = self.modifiers();
        // An unequal zone has a second value.
        if modifiers.contains(&Modifier::Unequal) && self.peek_number(0).is_none() {
            self.reasons.insert(Reason::MissingValue);
        }
        let datums = self.datums(tolerance.is_some());
        let labels: BTreeSet<&str> = datums.iter().flat_map(|d| d.label.split('-')).collect();
        let repeated = labels.len() < datums.iter().map(|d| d.label.split('-').count()).sum();
        use QifKind as K;
        let of_form = matches!(symbol, K::Straightness | K::Flatness | K::Circularity | K::Cylindricity);
        if repeated || (of_form && !datums.is_empty()) {
            self.reasons.insert(Reason::UnexpectedDatum);
        }
        let free = of_form || matches!(symbol, K::Position | K::LineProfile | K::SurfaceProfile);
        if datums.is_empty() && !free {
            self.reasons.insert(Reason::MissingDatum);
        }
        let open = !self.tokens.iter().any(|t| t.tok == Tok::Bar);
        if symbol == K::LineProfile && open && datums.is_empty() {
            self.reasons.insert(Reason::AmbiguousSymbol);
        }
        Frame { symbol, tolerance, zone, modifiers, datums }
    }
}
