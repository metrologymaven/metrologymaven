//! What the bytes of a text in a PDF mean: the characters and how wide each one is.
//!
//! A character that the file does not name is U+FFFD, never a guess: a font that holds only the
//! glyphs in use may number them as it likes.

use super::model::AutoTextError;
use super::pdf_extract::{Fix, PdfDoc, PdfVal};
use std::collections::BTreeMap;

/// The character of a code whose meaning the file does not state.
pub(super) const UNKNOWN: char = char::REPLACEMENT_CHARACTER;
/// Most mappings read from one character map, and most widths from one font.
const MAX_ENTRIES: usize = 100_000;
/// Width of a character that nothing states, in 1/1000 em.
const USUAL_WIDTH: i64 = 600;

/// One shown character.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Glyph {
    pub text: String,
    /// Advance in em, without character and word spacing.
    pub width: Fix,
    /// The one-byte code 32, to which word spacing applies.
    pub is_space_code: bool,
}

/// How the bytes divide into codes.
#[derive(Debug)]
enum Codes {
    One,
    Two,
    /// The code space ranges of an embedded character map: length in bytes, lowest and highest code.
    Ranges(Vec<(usize, u32, u32)>),
}

/// A font as a page uses it.
#[derive(Debug)]
pub(super) struct PdfFont {
    codes: Codes,
    to_unicode: CharMap,
    /// Text of the codes of a simple font by its encoding.
    encoding: BTreeMap<u32, String>,
    /// Character of each code of a composite font; `None` where they are equal.
    cids: Option<CharMap>,
    widths: RangeMap<Fix>,
    usual_width: Fix,
}

impl PdfFont {
    pub(super) fn read(doc: &PdfDoc<'_>, font: &PdfVal, glyphs: &GlyphTable) -> Result<PdfFont, AutoTextError> {
        let to_unicode = match doc.member(font, "ToUnicode")? {
            PdfVal::Null => CharMap::default(),
            _ => doc.member_stream(font, "ToUnicode")?.map(|b| CharMap::read(&b)).unwrap_or_default(),
        };
        if doc.member(font, "Subtype")?.as_name() == Some("Type0") {
            Self::composite(doc, font, to_unicode)
        } else {
            Self::simple(doc, font, to_unicode, glyphs)
        }
    }

    fn composite(doc: &PdfDoc<'_>, font: &PdfVal, to_unicode: CharMap) -> Result<PdfFont, AutoTextError> {
        let descendants = doc.member(font, "DescendantFonts")?;
        let first = descendants.as_arr().and_then(<[PdfVal]>::first).cloned().unwrap_or(PdfVal::Null);
        let cid_font = doc.resolve_val(&first, 0)?;
        let (codes, cids) = match doc.member_stream(font, "Encoding")? {
            Some(map) => {
                let map = CharMap::read(&map);
                (Codes::Ranges(map.spaces.clone()), Some(map))
            }
            None => (Codes::Two, None),
        };
        // Only here is the code itself the number that the widths go by.
        let direct = doc.member(font, "Encoding")?.as_name().is_some_and(|n| n.starts_with("Identity"));
        let mut widths = RangeMap::default();
        let listed = if direct || cids.is_some() { doc.member(&cid_font, "W")? } else { PdfVal::Null };
        let mut items = listed.as_arr().unwrap_or_default().iter();
        // `first [w w ...]` or `first last w`.
        while let (Some(first), Some(second)) = (items.next(), items.next()) {
            let Some(first) = code(first) else { break };
            match doc.resolve_val(second, 0)? {
                PdfVal::Arr(list) => {
                    for (cid, w) in (first..).zip(&list) {
                        widths.add(cid, cid, per_mille(w));
                    }
                }
                last => {
                    let (Some(last), Some(w)) = (code(&last), items.next()) else { break };
                    widths.add(first, last, per_mille(w));
                }
            }
        }
        let usual_width = match doc.member(&cid_font, "DW")? {
            PdfVal::Null => Fix::ONE,
            w => per_mille(&w),
        };
        Ok(PdfFont { codes, to_unicode, encoding: BTreeMap::new(), cids, widths, usual_width })
    }

    fn simple(
        doc: &PdfDoc<'_>,
        font: &PdfVal,
        to_unicode: CharMap,
        glyphs: &GlyphTable,
    ) -> Result<PdfFont, AutoTextError> {
        let descriptor = doc.member(font, "FontDescriptor")?;
        let base_font = doc.member(font, "BaseFont")?;
        let family = Family::of(base_font.as_name().unwrap_or_default());
        let mut encoding = BTreeMap::new();

        // The encoding that a font has when the file does not state one.
        let own = |encoding: &mut BTreeMap<u32, String>| -> Result<(), AutoTextError> {
            let symbolic = doc.member(&descriptor, "Flags")?.as_int().is_some_and(|f| f & 4 != 0);
            if let Some(program) = doc.member_stream(&descriptor, "FontFile")? {
                read_type1_encoding(&program, glyphs, encoding);
            } else if family == Family::Symbol {
                glyphs.fill(Encoding::Symbol, encoding);
            } else if family != Family::Dingbats && !symbolic {
                glyphs.fill(Encoding::Standard, encoding);
            }
            Ok(())
        };
        let stated = doc.member(font, "Encoding")?;
        let base = doc.member(&stated, "BaseEncoding")?;
        match stated.as_name().or(base.as_name()).and_then(Encoding::named) {
            Some(named) => glyphs.fill(named, &mut encoding),
            None => own(&mut encoding)?,
        }
        let differences = doc.member(&stated, "Differences")?;
        let mut at = 0u32;
        for item in differences.as_arr().unwrap_or_default() {
            match item {
                PdfVal::Name(name) => {
                    match glyphs.text(name) {
                        Some(text) => encoding.insert(at, text),
                        None => encoding.remove(&at),
                    };
                    at = at.saturating_add(1);
                }
                other => at = code(other).unwrap_or(at),
            }
        }

        // The widths of a Type 3 font are in its own glyph space.
        let matrix = doc.member(font, "FontMatrix")?;
        let scale = matrix.as_arr().and_then(<[PdfVal]>::first).and_then(PdfVal::as_fix);
        let in_em = |w: &PdfVal| match (scale, w.as_fix()) {
            (Some(scale), Some(w)) => w.mul(scale).abs(),
            _ => per_mille(w),
        };
        let mut widths = RangeMap::default();
        let listed = doc.member(font, "Widths")?;
        if let Some(list) = listed.as_arr() {
            let first = code(&doc.member(font, "FirstChar")?).unwrap_or(0);
            for (at, w) in (first..).zip(list) {
                widths.add(at, at, in_em(&doc.resolve_val(w, 0)?));
            }
        } else {
            for (&at, text) in &encoding {
                if let Some(w) = text.chars().next().and_then(|c| glyphs.width(c, family)) {
                    widths.add(at, at, Fix::per_mille(w));
                }
            }
        }
        let usual_width = match doc.member(&descriptor, "MissingWidth")? {
            PdfVal::Null if listed.as_arr().is_some() => Fix::ZERO,
            PdfVal::Null => Fix::per_mille(USUAL_WIDTH),
            w => in_em(&w),
        };
        Ok(PdfFont { codes: Codes::One, to_unicode, encoding, cids: None, widths, usual_width })
    }

    /// The characters that `raw` shows in this font.
    pub(super) fn glyphs(&self, raw: &[u8]) -> Vec<Glyph> {
        let mut out = Vec::new();
        let mut rest = raw;
        while !rest.is_empty() {
            let len = self.code_len(rest).clamp(1, rest.len());
            let (bytes, after) = rest.split_at(len);
            rest = after;
            let code = be_code(bytes);
            let text = self.to_unicode.text(code).or_else(|| self.encoding.get(&code).cloned());
            let cid = self.cids.as_ref().map_or(Some(code), |map| map.cid(code));
            out.push(Glyph {
                text: text.map_or_else(|| UNKNOWN.to_string(), without_ligatures),
                width: cid.and_then(|c| self.widths.get(c)).map_or(self.usual_width, |(_, w)| *w),
                is_space_code: len == 1 && code == 32,
            });
        }
        out
    }

    fn code_len(&self, rest: &[u8]) -> usize {
        match &self.codes {
            Codes::One => 1,
            Codes::Two => 2,
            Codes::Ranges(ranges) => {
                let fits = |&(len, lo, hi): &(usize, u32, u32)| {
                    rest.get(..len).is_some_and(|b| {
                        // Each byte has its own range.
                        (0..len).all(|i| {
                            let byte = |v: u32| v.to_be_bytes()[4 - len + i];
                            (byte(lo)..=byte(hi)).contains(&b[i])
                        })
                    })
                };
                ranges.iter().filter(|r| fits(r)).map(|r| r.0).min().unwrap_or(2)
            }
        }
    }
}

fn code(v: &PdfVal) -> Option<u32> {
    v.as_int().and_then(|i| u32::try_from(i).ok())
}

fn be_code(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |v, &b| (v << 8) | u32::from(b))
}

fn per_mille(v: &PdfVal) -> Fix {
    v.as_fix().unwrap_or(Fix::ZERO).mul(Fix::per_mille(1))
}

/// One character that stands for two or three letters, written as these letters.
fn without_ligatures(text: String) -> String {
    const LETTERS: [(char, &str); 7] = [
        ('\u{FB00}', "ff"),
        ('\u{FB01}', "fi"),
        ('\u{FB02}', "fl"),
        ('\u{FB03}', "ffi"),
        ('\u{FB04}', "ffl"),
        ('\u{FB05}', "st"),
        ('\u{FB06}', "st"),
    ];
    if text.is_ascii() {
        return text;
    }
    LETTERS.iter().fold(text, |text, (one, letters)| text.replace(*one, letters))
}

/// Values of ranges of codes that do not overlap; a later range wins over an earlier one that begins
/// at the same code.
#[derive(Debug)]
struct RangeMap<T>(BTreeMap<u32, (u32, T)>);

impl<T> Default for RangeMap<T> {
    fn default() -> Self {
        RangeMap(BTreeMap::new())
    }
}

impl<T> RangeMap<T> {
    fn add(&mut self, lo: u32, hi: u32, value: T) {
        if self.0.len() < MAX_ENTRIES {
            self.0.insert(lo, (hi, value));
        }
    }

    /// The first code of the range around `code`, and the range's value.
    fn get(&self, code: u32) -> Option<(u32, &T)> {
        let (&lo, (hi, value)) = self.0.range(..=code).next_back()?;
        (code <= *hi).then_some((lo, value))
    }
}

/// A character map: `ToUnicode`, or the encoding of a composite font.
#[derive(Debug, Default)]
struct CharMap {
    spaces: Vec<(usize, u32, u32)>,
    /// UTF-16 text of the first code of a range; the last unit counts up.
    texts: RangeMap<Vec<u16>>,
    cids: RangeMap<u32>,
}

#[derive(Debug, PartialEq)]
enum MapTok<'a> {
    Hex(Vec<u8>),
    Open,
    Close,
    Word(&'a [u8]),
}

impl CharMap {
    fn read(data: &[u8]) -> CharMap {
        let mut map = CharMap::default();
        let mut pos = 0;
        // The operands since the last operator.
        let mut args: Vec<MapTok<'_>> = Vec::new();
        while let Some(tok) = next_map_tok(data, &mut pos) {
            match tok {
                MapTok::Word(w) if w.starts_with(b"begin") => args.clear(),
                MapTok::Word(w) if w.starts_with(b"end") => {
                    map.add_section(&w[3..], &args);
                    args.clear();
                }
                tok if args.len() < MAX_ENTRIES => args.push(tok),
                _ => {}
            }
        }
        map
    }

    fn add_section(&mut self, kind: &[u8], args: &[MapTok<'_>]) {
        let mut items = args.iter();
        let hex = |t: Option<&MapTok<'_>>| match t {
            Some(MapTok::Hex(b)) if (1..=4).contains(&b.len()) => Some((b.len(), be_code(b))),
            _ => None,
        };
        let number = |t: Option<&MapTok<'_>>| match t {
            Some(MapTok::Word(w)) => std::str::from_utf8(w).ok().and_then(|w| w.parse::<u32>().ok()),
            _ => None,
        };
        while let Some((len, lo)) = hex(items.next()) {
            match kind {
                b"codespacerange" => {
                    let Some((_, hi)) = hex(items.next()) else { return };
                    if self.spaces.len() < 256 {
                        self.spaces.push((len, lo, hi));
                    }
                }
                b"bfchar" => {
                    let Some(MapTok::Hex(text)) = items.next() else { return };
                    self.texts.add(lo, lo, utf16(text));
                }
                b"bfrange" => {
                    let Some((_, hi)) = hex(items.next()) else { return };
                    match items.next() {
                        Some(MapTok::Hex(text)) => self.texts.add(lo, hi, utf16(text)),
                        Some(MapTok::Open) => {
                            for at in lo.. {
                                let Some(MapTok::Hex(text)) = items.next() else { break };
                                if at <= hi {
                                    self.texts.add(at, at, utf16(text));
                                }
                            }
                        }
                        _ => return,
                    }
                }
                b"cidchar" => {
                    let Some(cid) = number(items.next()) else { return };
                    self.cids.add(lo, lo, cid);
                }
                b"cidrange" => {
                    let (Some((_, hi)), Some(cid)) = (hex(items.next()), number(items.next())) else { return };
                    self.cids.add(lo, hi, cid);
                }
                _ => return,
            }
        }
    }

    fn text(&self, code: u32) -> Option<String> {
        let (lo, units) = self.texts.get(code)?;
        let mut units = units.clone();
        let last = units.last_mut()?;
        *last = u16::try_from(u32::from(*last).checked_add(code - lo)?).ok()?;
        let text: String = char::decode_utf16(units).map(|c| c.unwrap_or(UNKNOWN)).collect();
        // Some writers map what they cannot name to NUL.
        (!text.contains('\0')).then_some(text)
    }

    fn cid(&self, code: u32) -> Option<u32> {
        self.cids.get(code).and_then(|(lo, cid)| cid.checked_add(code - lo))
    }
}

fn utf16(bytes: &[u8]) -> Vec<u16> {
    match bytes {
        [one] => vec![u16::from(*one)],
        _ => bytes.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect(),
    }
}

fn next_map_tok<'a>(data: &'a [u8], pos: &mut usize) -> Option<MapTok<'a>> {
    loop {
        let &b = data.get(*pos)?;
        *pos += 1;
        let rest = &data[*pos..];
        match b {
            b'[' => return Some(MapTok::Open),
            b']' => return Some(MapTok::Close),
            b'%' => *pos += rest.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(rest.len()),
            b'<' if rest.first() != Some(&b'<') => {
                let len = rest.iter().position(|&b| b == b'>').unwrap_or(rest.len());
                let digits: Vec<u8> =
                    rest[..len].iter().filter_map(|&b| char::from(b).to_digit(16)).map(|d| d as u8).collect();
                *pos += len + 1;
                return Some(MapTok::Hex(
                    digits.chunks(2).map(|d| d[0] << 4 | d.get(1).copied().unwrap_or(0)).collect(),
                ));
            }
            _ if b.is_ascii_alphanumeric() => {
                let len = rest.iter().position(|b| !b.is_ascii_alphanumeric()).unwrap_or(rest.len());
                let start = *pos - 1;
                *pos += len;
                return Some(MapTok::Word(&data[start..*pos]));
            }
            _ => {}
        }
    }
}

/// Reads `dup 43 /plus put` from the plain part of a Type 1 font program.
fn read_type1_encoding(program: &[u8], glyphs: &GlyphTable, out: &mut BTreeMap<u32, String>) {
    let end = program.windows(5).position(|w| w == b"eexec").unwrap_or(program.len());
    let plain = String::from_utf8_lossy(&program[..end]);
    let Some((_, body)) = plain.split_once("/Encoding") else { return };
    if body.trim_start().starts_with("StandardEncoding") {
        return glyphs.fill(Encoding::Standard, out);
    }
    let body = body.split_once("readonly").map_or(body, |(b, _)| b);
    for entry in body.split("dup ").skip(1) {
        let mut words = entry.split_whitespace();
        let at = words.next().and_then(|w| w.parse().ok());
        let name = words.next().and_then(|w| w.strip_prefix('/'));
        if let (Some(at @ 0..=255), Some(text)) = (at, name.and_then(|n| glyphs.text(n))) {
            out.insert(at, text);
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Encoding {
    WinAnsi,
    MacRoman,
    Standard,
    Symbol,
}

impl Encoding {
    fn named(name: &str) -> Option<Encoding> {
        match name {
            "WinAnsiEncoding" => Some(Encoding::WinAnsi),
            "MacRomanEncoding" => Some(Encoding::MacRoman),
            "StandardEncoding" => Some(Encoding::Standard),
            _ => None,
        }
    }
}

/// The standard font whose widths a font has that comes without its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Courier,
    /// Column of the widths in the table.
    Other(usize),
    Symbol,
    Dingbats,
}

impl Family {
    fn of(base_font: &str) -> Family {
        let name = base_font.split_once('+').map_or(base_font, |(_, n)| n).to_ascii_lowercase();
        let bold = name.contains("bold");
        let slanted = name.contains("italic") || name.contains("oblique");
        if name.contains("courier") {
            Family::Courier
        } else if name.starts_with("symbol") {
            Family::Symbol
        } else if name.contains("dingbats") {
            Family::Dingbats
        } else if name.contains("times") {
            Family::Other(2 + usize::from(bold) + 2 * usize::from(slanted))
        } else {
            Family::Other(usize::from(bold))
        }
    }
}

struct GlyphRow {
    char: char,
    codes: [&'static str; 4],
    widths: [Option<i64>; 7],
}

/// The table of `glyphs.txt`.
pub(super) struct GlyphTable(BTreeMap<&'static str, GlyphRow>);

impl GlyphTable {
    pub(super) fn new() -> GlyphTable {
        let row = |line: &'static str| {
            let mut words = line.split(' ');
            let char = char::from_u32(u32::from_str_radix(words.next()?, 16).ok()?)?;
            let name = words.next()?;
            let codes = [words.next()?, words.next()?, words.next()?, words.next()?];
            let mut widths = [None; 7];
            for (w, text) in widths.iter_mut().zip(words) {
                *w = text.parse().ok();
            }
            Some((name, GlyphRow { char, codes, widths }))
        };
        GlyphTable(include_str!("glyphs.txt").lines().filter(|l| !l.starts_with('#')).filter_map(row).collect())
    }

    fn fill(&self, encoding: Encoding, out: &mut BTreeMap<u32, String>) {
        for row in self.0.values() {
            for code in row.codes[encoding as usize].split(',') {
                if let Ok(code) = u32::from_str_radix(code, 16) {
                    out.insert(code, row.char.to_string());
                }
            }
        }
    }

    /// The text of a glyph name: of the table, `uni20AC`, `u1F600`, or several of these as in `f_i`;
    /// a suffix such as `.alt` does not count (Adobe Glyph List Specification).
    fn text(&self, name: &str) -> Option<String> {
        let name = name.split_once('.').map_or(name, |(n, _)| n);
        name.split('_').map(|part| self.part(part)).collect()
    }

    fn part(&self, name: &str) -> Option<String> {
        if let Some(row) = self.0.get(name) {
            return Some(row.char.to_string());
        }
        let hex = |digits: &str| {
            let ok = digits.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b));
            if ok {
                u32::from_str_radix(digits, 16).ok().and_then(char::from_u32)
            } else {
                None
            }
        };
        if let Some(digits) = name.strip_prefix("uni").filter(|d| d.len() >= 4 && d.len() % 4 == 0 && d.is_ascii()) {
            return (0..digits.len()).step_by(4).map(|i| hex(&digits[i..i + 4])).collect();
        }
        name.strip_prefix('u').filter(|d| (4..=6).contains(&d.len())).and_then(hex).map(String::from)
    }

    fn width(&self, char: char, family: Family) -> Option<i64> {
        let column = match family {
            Family::Courier => return Some(600),
            Family::Other(column) => column,
            Family::Symbol => 6,
            Family::Dingbats => return None,
        };
        self.0.values().filter(|row| row.char == char).find_map(|row| row.widths[column])
    }
}
