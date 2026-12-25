//! Characters to tokens: numbers, words and the symbols of technical drawings, in Unicode or in
//! the `%%` codes of common CAD systems.

use super::model::Modifier;
use fid_gdt::chars::model::QifKind;

/// Most digits of a number (the limit of `fid_num::kdec` and of an authored quantity).
pub const MAX_DIGITS: usize = 40;

/// What stands between a token and the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Gap {
    /// Nothing.
    None,
    /// Blank space.
    Space,
}

/// An unsigned number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Number {
    /// Digits on both sides of a point, or digits alone. Trailing zeros are kept.
    pub decimal: String,
    /// Written with a comma.
    pub comma: bool,
    /// Written without a digit before the point.
    pub bare_point: bool,
}

impl Number {
    /// Digits after the point; 0 for a whole number.
    pub fn decimals(&self) -> usize {
        self.decimal.split_once('.').map_or(0, |(_, f)| f.len())
    }
    /// Whether the number is written with a point or comma.
    pub fn has_point(&self) -> bool {
        self.decimals() > 0
    }
    /// A whole number of 1 to 4 digits without a leading zero.
    pub fn count(&self) -> Option<u32> {
        let d = &self.decimal;
        (!self.has_point() && d.len() <= 4 && !d.starts_with('0')).then(|| d.parse().ok()).flatten()
    }
    /// Whether every digit is zero.
    pub fn is_zero(&self) -> bool {
        self.decimal.bytes().all(|b| matches!(b, b'0' | b'.'))
    }
}

/// One token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tok {
    Number(Number),
    /// Letters, as written.
    Word(String),
    Plus,
    Minus,
    PlusMinus,
    Times,
    Diameter,
    Square,
    Degree,
    Inch,
    Open,
    Close,
    OpenBracket,
    CloseBracket,
    Slash,
    /// The line between two compartments, as a character.
    Bar,
    Depth,
    /// Counterbore, countersink or spotface.
    Feature,
    Symbol(QifKind),
    Modifier(Modifier),
    /// Anything else, or digits that are not one number.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub tok: Tok,
    pub gap: Gap,
}

impl Token {
    /// The word in capitals, if it is one of ASCII letters.
    pub fn word(&self) -> Option<String> {
        match &self.tok {
            Tok::Word(w) if w.is_ascii() => Some(w.to_ascii_uppercase()),
            _ => None,
        }
    }
}

fn symbol(c: char) -> Option<Tok> {
    Some(match c {
        'Ø' | 'ø' | '⌀' | '∅' | 'Φ' | 'φ' | 'ϕ' => Tok::Diameter,
        '□' | '◻' => Tok::Square,
        '°' | 'º' | '˚' => Tok::Degree,
        '±' => Tok::PlusMinus,
        '+' => Tok::Plus,
        '-' | '‐' | '‑' | '‒' | '–' | '—' | '−' => Tok::Minus,
        '×' => Tok::Times,
        '(' => Tok::Open,
        ')' => Tok::Close,
        '[' => Tok::OpenBracket,
        ']' => Tok::CloseBracket,
        '/' => Tok::Slash,
        '"' | '″' => Tok::Inch,
        '|' | '│' => Tok::Bar,
        '↧' => Tok::Depth,
        '⌴' | '⌵' => Tok::Feature,
        '⏤' => Tok::Symbol(QifKind::Straightness),
        '⏥' => Tok::Symbol(QifKind::Flatness),
        '○' => Tok::Symbol(QifKind::Circularity),
        '⌭' => Tok::Symbol(QifKind::Cylindricity),
        '⌒' => Tok::Symbol(QifKind::LineProfile),
        '⌓' => Tok::Symbol(QifKind::SurfaceProfile),
        '∠' => Tok::Symbol(QifKind::Angularity),
        '⟂' | '⊥' => Tok::Symbol(QifKind::Perpendicularity),
        '∥' | '⫽' => Tok::Symbol(QifKind::Parallelism),
        '⌖' => Tok::Symbol(QifKind::Position),
        '◎' => Tok::Symbol(QifKind::Concentricity),
        '⌯' => Tok::Symbol(QifKind::Symmetry),
        '↗' => Tok::Symbol(QifKind::CircularRunout),
        '⌰' => Tok::Symbol(QifKind::TotalRunout),
        'Ⓜ' => Tok::Modifier(Modifier::Maximum),
        'Ⓛ' => Tok::Modifier(Modifier::Least),
        'Ⓢ' => Tok::Modifier(Modifier::Regardless),
        'Ⓟ' => Tok::Modifier(Modifier::Projected),
        'Ⓕ' => Tok::Modifier(Modifier::FreeState),
        'Ⓣ' => Tok::Modifier(Modifier::TangentPlane),
        'Ⓤ' => Tok::Modifier(Modifier::Unequal),
        'Ⓔ' => Tok::Modifier(Modifier::Envelope),
        'Ⓡ' => Tok::Modifier(Modifier::Reciprocity),
        _ => return None,
    })
}

/// A number or, when the digits and separators are not one number, [`Tok::Unknown`].
fn number(text: &str) -> Tok {
    let separators = text.matches(['.', ',']).count();
    let digits = text.len().saturating_sub(separators);
    let ends_in_digit = text.ends_with(|c: char| c.is_ascii_digit());
    if separators > 1 || digits > MAX_DIGITS || !ends_in_digit || text.starts_with(',') {
        return Tok::Unknown;
    }
    let bare_point = text.starts_with('.');
    let decimal = format!("{}{}", if bare_point { "0" } else { "" }, text.replace(',', "."));
    Tok::Number(Number { decimal, comma: text.contains(','), bare_point })
}

/// The tokens of a line, made of pieces of text with the gap before each.
pub fn tokens<'a>(pieces: impl IntoIterator<Item = (Gap, &'a str)>) -> Vec<Token> {
    let mut chars: Vec<(char, Gap)> = Vec::new();
    for (gap, piece) in pieces {
        let mut gap = gap;
        for c in piece.chars() {
            if c.is_whitespace() {
                gap = gap.max(Gap::Space);
            } else {
                chars.push((c, gap));
                gap = Gap::None;
            }
        }
    }
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    while let Some(&(c, gap)) = chars.get(i) {
        // The end of the characters that belong together, with no gap between them.
        let end = |from: usize, belongs: fn(char) -> bool| {
            let more = chars.get(from..).unwrap_or(&[]);
            from + more.iter().take_while(|(c, g)| *g == Gap::None && belongs(*c)).count()
        };
        let text = |to: usize| chars.get(i..to).unwrap_or(&[]).iter().map(|(c, _)| *c).collect::<String>();
        // Whether the `n` characters from here on have no gap between them.
        let joined = |n: usize| (1..n).all(|k| chars.get(i + k).is_some_and(|(_, g)| *g == Gap::None));
        let next_digit = chars.get(i + 1).is_some_and(|(c, g)| *g == Gap::None && c.is_ascii_digit());
        let (tok, next) = if c.is_ascii_digit() || (c == '.' && next_digit) {
            let to = end(i + 1, |c| c.is_ascii_digit() || matches!(c, '.' | ','));
            (number(&text(to)), to)
        } else if let Some(tok) = symbol(c) {
            match tok {
                Tok::Plus if joined(3) && text(i + 3) == "+/-" => (Tok::PlusMinus, i + 3),
                tok => (tok, i + 1),
            }
        } else if c.is_alphabetic() {
            let to = end(i + 1, |c| c.is_alphabetic() && symbol(c).is_none());
            (Tok::Word(text(to)), to)
        } else if c == '%' && joined(3) {
            match text(i + 3).to_ascii_lowercase().as_str() {
                "%%c" => (Tok::Diameter, i + 3),
                "%%d" => (Tok::Degree, i + 3),
                "%%p" => (Tok::PlusMinus, i + 3),
                _ => (Tok::Unknown, i + 1),
            }
        } else if c == '.' && gap == Gap::None && matches!(out.last(), Some(Token { tok: Tok::Word(_), .. })) {
            let goes_on = chars.get(i + 1).is_some_and(|(c, g)| *g == Gap::None && !matches!(c, ')' | ']'));
            if !goes_on {
                // The end of an abbreviation such as `TYP.`
                i += 1;
                continue;
            }
            (Tok::Unknown, i + 1)
        } else {
            (Tok::Unknown, i + 1)
        };
        // `0.0#` is a number with something over its end. Half of a number is not a number.
        if let (Tok::Unknown, Gap::None, Some(Token { tok: last @ Tok::Number(_), .. })) = (&tok, gap, out.last_mut()) {
            *last = Tok::Unknown;
        }
        out.push(Token { tok, gap });
        i = next.max(i + 1);
    }
    out
}
