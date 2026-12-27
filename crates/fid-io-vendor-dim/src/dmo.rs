//! DMIS output files (`.dmo`; `ISO 22093`, `ANSI/DMIS 105.x`), as CMM software writes them.
//!
//! # Documents
//!
//! - Hexagon, PC-DMIS Help Center, "Output to a DMIS File",
//!   <https://docs.hexagonmi.com/pcdmis/2022.1/en/helpcenter/mergedprojects/core/04_file_bas_topics/Output_to_a_DMIS_File.htm>:
//!   what a `.dmo` file is, features with their results, optional nominal features.
//! - Hexagon, "PC-DMIS 3.1 characterization file", section "OUTPUT",
//!   <https://files.ms.hexagonmi.com/public/docs/DMIS/PC-DMIS_3_1_CHARACTERIZATION_FILE.TXT>:
//!   the statements, feature and tolerance types and unit words of an output file.
//! - `ISO 22093`, annex A.6 to A.11, published preview,
//!   <https://www.normsplash.com/Samples/AS/115338761/AS-ISO-22093-2004-en-3.pdf>: the
//!   parameters of planes, points, circles and unbounded lines, two-sided tolerances, comments,
//!   `FILNAM/` first and `ENDFIL` last, and a tolerance result.
//! - NIST, NISTIR 6252, "The NIST DMIS Interpreter, version 2",
//!   <https://nvlpubs.nist.gov/nistpubs/Legacy/IR/nistir6252.pdf>: cylinders and unit words.
//!
//! # Reading
//!
//! - **Unit.** `UNITS/` names it and may change it on the way. Before the first one the caller
//!   must give it, else `unit_required`.
//! - **Features.** `F()` (nominal) and `FA()` (actual) of `POINT`, `PLANE`, `CIRCLE`, `CYLNDR`
//!   and `LINE,UNBND` in `CART` form. That an actual feature has the parameters of its nominal
//!   one is `[unverified]`, and `unverified.actual_parameters` in the metadata says so; a different
//!   number of parameters is counted, not guessed. Every other type and the `POL` form are counted.
//! - **Tolerance results.** `TA()` gives the file's own verdict word and its first number as
//!   [`TranscribedCharacteristic::reported`]. What that number is (a deviation from nominal or
//!   the size itself) is not in these documents `[unverified]`, so it is never presented as a
//!   measured value. All further parameters are carried as text.
//! - **Coordinate tolerances.** `CORTOL` names what it limits. `XAXIS`, `YAXIS`, `ZAXIS`,
//!   `RADIAL` and its older form `RADIUS` are lengths; with `ANGLE` or any other word the
//!   numbers stay as written with [`Quantity::Unknown`], and its limits are counted.
//! - **Zone kind.** `2D` or `3D` in a `POS` result is carried as text, not read as its number.
//! - **Quantity.** Sizes, coordinates and the zones of form, orientation, location and run-out
//!   tolerances are lengths; `ANGL` and `ANGLB` are angles; any other tolerance type keeps its
//!   number as written with [`Quantity::Unknown`].
//! - **Limits.** `T()` limits are attached to every later result of the same label for `DIAM`, `RAD`,
//!   `WIDTH` and `CORTOL`, lower limit first, if type and coordinate are the same; else that is
//!   counted. Other tolerance definitions are counted.
//! - **Labels** of more than 256 bytes are refused. That is a limit of this reader.
//! - **Counted** ([`TranscribedTable::skipped`]): every other statement by its major word.
//!   Among them are coordinate-system changes (`DATSET`, `TRANS`, `ROTATE`, `RECALL`), so
//!   features of one file need not share a coordinate system.
//! - Several files appended to each other are refused.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use fid_geo_frame::LengthUnit;
use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::text::{end_of, insert_lexical, malformed, number, number_at, push, tally, untrusted, Lines};
use crate::{
    DecodeOptions, DimFormat, FeatureRole, FileUnit, Quantity, TranscribedCharacteristic, TranscribedFeature,
    TranscribedTable,
};

fn is_comment(line: &[u8]) -> bool {
    line.trim_ascii_start().starts_with(b"$$")
}

/// What a `CORTOL` limits, in one canonical spelling; empty for the other types (zero allocation).
fn coordinate_axis(kind: &[u8], fields: &[&[u8]]) -> &'static [u8] {
    if !kind.eq_ignore_ascii_case(b"CORTOL") {
        return b"";
    }
    match fields.get(1) {
        Some(f) if f.eq_ignore_ascii_case(b"XAXIS") => b"XAXIS",
        Some(f) if f.eq_ignore_ascii_case(b"YAXIS") => b"YAXIS",
        Some(f) if f.eq_ignore_ascii_case(b"ZAXIS") => b"ZAXIS",
        Some(f) if f.eq_ignore_ascii_case(b"RADIAL") || f.eq_ignore_ascii_case(b"RADIUS") => b"RADIAL",
        _ => b"",
    }
}

fn checked_label(label: &[u8], at: Position) -> Result<(), IoError> {
    if label.len() > MAX_LABEL {
        return Err(malformed(at, "dmo_label_too_long"));
    }
    Ok(())
}

/// Whether a `CORTOL` limits a length: the word after it can also be `ANGLE` (zero allocation).
fn coordinate_is_length(fields: &[&[u8]]) -> bool {
    fields.get(1).is_some_and(|f| {
        f.eq_ignore_ascii_case(b"XAXIS")
            || f.eq_ignore_ascii_case(b"YAXIS")
            || f.eq_ignore_ascii_case(b"ZAXIS")
            || f.eq_ignore_ascii_case(b"RADIAL")
            || f.eq_ignore_ascii_case(b"RADIUS")
    })
}

fn starts_with_word(text: &[u8], word: &[u8]) -> bool {
    text.get(..word.len()).is_some_and(|t| t.eq_ignore_ascii_case(word))
}

/// True if the first statement is `FILNAM/`.
pub(crate) fn looks_like_dmo(head: &[u8]) -> bool {
    Lines::new(head)
        .map(|l| l.bytes.trim_ascii())
        .find(|l| !l.is_empty() && !is_comment(l))
        .is_some_and(|l| starts_with_word(l, b"FILNAM/"))
}

/// Splits at `separator` outside quotes and parentheses.
fn split_outside(text: &[u8], separator: u8) -> impl Iterator<Item = &[u8]> {
    let mut quoted = false;
    let mut depth = 0u32;
    text.split(move |&b| {
        match b {
            b'\'' => quoted = !quoted,
            b'(' if !quoted => depth = depth.saturating_add(1),
            b')' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
        b == separator && !quoted && depth == 0
    })
    .map(<[u8]>::trim_ascii)
}

/// Splits `text` at the first `separator` outside single quotes and parentheses.
fn split_once_outside(text: &[u8], separator: u8) -> Option<(&[u8], &[u8])> {
    let mut quoted = false;
    let mut depth = 0u32;
    for (idx, &b) in text.iter().enumerate() {
        match b {
            b'\'' => quoted = !quoted,
            b'(' if !quoted => depth = depth.saturating_add(1),
            b')' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
        if b == separator && !quoted && depth == 0 {
            let l = text.get(..idx)?.trim_ascii();
            let r = text.get(idx + 1..)?.trim_ascii();
            return Some((l, r));
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FuncWord {
    F,
    Fa,
    T,
    Ta,
    Other,
}

/// `FA(NAME)` split into its function word and the label as written (zero allocation).
fn labelled(text: &[u8]) -> Option<(FuncWord, &[u8])> {
    let open = text.iter().position(|&b| b == b'(')?;
    let label = text.get(open + 1..)?.strip_suffix(b")")?.trim_ascii();
    let word = text.get(..open)?.trim_ascii();
    // The longest function word has two letters.
    if word.is_empty() || word.len() > 2 || label.is_empty() {
        return None;
    }
    let kind = if word.eq_ignore_ascii_case(b"F") {
        FuncWord::F
    } else if word.eq_ignore_ascii_case(b"FA") {
        FuncWord::Fa
    } else if word.eq_ignore_ascii_case(b"T") {
        FuncWord::T
    } else if word.eq_ignore_ascii_case(b"TA") {
        FuncWord::Ta
    } else {
        FuncWord::Other
    };
    Some((kind, label))
}

#[derive(Clone, Copy, PartialEq)]
enum AngleUnit {
    Degree,
    Radian,
    /// Degrees, minutes, seconds: not a plain number.
    Sexagesimal,
}

/// Metadata key: positions and diameters of actual features rest on an assumption.
const ACTUAL_PARAMETERS: &str = "unverified.actual_parameters";

/// Longest label in bytes. A limit of this reader, not of the standard: a row repeats the label of its
/// feature, so a long one would make a small file a large result.
const MAX_LABEL: usize = 256;

struct Limits {
    kind: &'static [u8],
    /// The coordinate a `CORTOL` limits, empty for the other types.
    axis: &'static [u8],
    lower: f64,
    upper: f64,
    lower_raw: UntrustedText,
    upper_raw: UntrustedText,
    /// Whether a result has used them.
    used: bool,
}

struct Reader<'b> {
    table: TranscribedTable,
    budget: &'b mut Budget,
    given: Option<LengthUnit>,
    unit: Option<FileUnit>,
    angle: Option<AngleUnit>,
    limits: BTreeMap<Vec<u8>, Limits>,
    /// The one feature of the last `OUTPUT/` statement and the results it announced.
    output: Option<(Arc<UntrustedText>, BTreeSet<Vec<u8>>)>,
}

/// Parses a DMIS output file into a [`TranscribedTable`].
pub fn parse_dmo(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<TranscribedTable, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let mut reader = Reader {
        table: TranscribedTable::new(DimFormat::DmisOutput),
        budget,
        given: options.length_unit,
        unit: None,
        angle: None,
        limits: BTreeMap::new(),
        output: None,
    };
    let truncated = IoError::TruncatedFile { at: end_of(bytes) };
    let mut lines = Lines::new(bytes);
    let mut first = true;
    let mut ended = false;
    while let Some(line) = lines.next() {
        reader.budget.charge_elements(1, line.at)?;
        if line.bytes.trim_ascii().is_empty() || is_comment(line.bytes) {
            continue;
        }
        if ended {
            return Err(malformed(line.at, "dmo_text_after_endfil"));
        }
        let mut joined = Vec::new();
        let mut part = line.bytes.trim_ascii();
        // A single trailing `$` (never a `$$` comment line or trailing `$$`) continues on the next non-comment line.
        while !is_comment(part) {
            let Some(head) = part.strip_suffix(b"$").filter(|h| !h.ends_with(b"$")) else {
                break;
            };
            for b in head {
                push(&mut joined, *b, reader.budget, line.at)?;
            }
            loop {
                let next = lines.next().ok_or(truncated.clone())?;
                reader.budget.charge_elements(1, next.at)?;
                let trimmed = next.bytes.trim_ascii();
                if is_comment(trimmed) {
                    continue;
                }
                part = trimmed;
                break;
            }
        }
        let statement = if joined.is_empty() {
            part
        } else {
            for b in part {
                push(&mut joined, *b, reader.budget, line.at)?;
            }
            joined.as_slice()
        };
        if first && ![&b"FILNAM/"[..], b"DMISMN/", b"DMISMD/"].iter().any(|w| starts_with_word(statement, w)) {
            return Err(malformed(line.at, "dmo_bad_header"));
        }
        first = false;
        if statement.eq_ignore_ascii_case(b"ENDFIL") {
            ended = true;
            continue;
        }
        reader.statement(statement, line.at)?;
    }
    if !ended {
        return Err(truncated);
    }
    let end = end_of(bytes);
    for limits in reader.limits.values().filter(|l| !l.used) {
        // Defined but never reported on.
        let mut buf = [0u8; 80];
        let len = write_joined_upper(&mut buf, b"T()=TOL/", limits.kind);
        tally(&mut reader.table.skipped, buf.get(..len).unwrap_or(&buf), reader.budget, end)?;
    }
    Ok(reader.table)
}

/// Writes `prefix` + up to 64 uppercased bytes of `word` into a fixed stack buffer (zero alloc).
fn write_joined_upper(buf: &mut [u8; 80], prefix: &[u8], word: &[u8]) -> usize {
    let mut n = 0usize;
    for &b in prefix {
        if let Some(slot) = buf.get_mut(n) {
            *slot = b;
            n += 1;
        }
    }
    for &b in word.iter().take(64) {
        if let Some(slot) = buf.get_mut(n) {
            *slot = b.to_ascii_uppercase();
            n += 1;
        }
    }
    n
}

fn canonical_limit_kind(kind: &[u8]) -> Option<&'static [u8]> {
    if kind.eq_ignore_ascii_case(b"DIAM") {
        Some(b"DIAM")
    } else if kind.eq_ignore_ascii_case(b"RAD") {
        Some(b"RAD")
    } else if kind.eq_ignore_ascii_case(b"WIDTH") {
        Some(b"WIDTH")
    } else if kind.eq_ignore_ascii_case(b"CORTOL") {
        Some(b"CORTOL")
    } else {
        None
    }
}

fn is_length_tolerance_kind(kind: &[u8]) -> bool {
    const KINDS: &[&[u8]] = &[
        b"DIAM", b"RAD", b"WIDTH", b"CORTOL", b"DISTB", b"FLAT", b"STRGHT", b"CIRLTY", b"CYLCTY", b"CONCEN", b"POS",
        b"PARLEL", b"PERP", b"PROFL", b"PROFP", b"PROFS", b"CRNOUT", b"TRNOUT",
    ];
    KINDS.iter().any(|&k| kind.eq_ignore_ascii_case(k))
}

impl Reader<'_> {
    fn skip(&mut self, name: &[u8], at: Position) -> Result<(), IoError> {
        tally(&mut self.table.skipped, name, self.budget, at)
    }

    fn skip_upper(&mut self, word: &[u8], at: Position) -> Result<(), IoError> {
        let mut buf = [0u8; 256];
        let len = word.len().min(buf.len());
        for (dst, &src) in buf.iter_mut().zip(word.iter().take(len)) {
            *dst = src.to_ascii_uppercase();
        }
        self.skip(buf.get(..len).unwrap_or(&buf), at)
    }

    fn skip_joined_upper(&mut self, prefix: &[u8], word: &[u8], at: Position) -> Result<(), IoError> {
        let mut buf = [0u8; 80];
        let len = write_joined_upper(&mut buf, prefix, word);
        self.skip(buf.get(..len).unwrap_or(&buf), at)
    }

    fn text(&mut self, v: &[u8], at: Position) -> Result<UntrustedText, IoError> {
        untrusted(v, self.budget, at)
    }

    fn text_upper(&mut self, v: &[u8], at: Position) -> Result<UntrustedText, IoError> {
        if v.len() <= 64 {
            let mut buf = [0u8; 64];
            let len = v.len();
            for (dst, &src) in buf.iter_mut().zip(v.iter()) {
                *dst = src.to_ascii_uppercase();
            }
            return self.text(buf.get(..len).unwrap_or(&buf), at);
        }
        let mut upper = Vec::new();
        for &b in v {
            push(&mut upper, b.to_ascii_uppercase(), self.budget, at)?;
        }
        self.text(&upper, at)
    }

    fn unit(&self) -> Result<FileUnit, IoError> {
        self.unit.map_or_else(|| FileUnit::resolve(None, self.given), Ok)
    }

    fn statement(&mut self, text: &[u8], at: Position) -> Result<(), IoError> {
        let (left, right) = match split_once_outside(text, b'=') {
            Some((l, r)) => match labelled(l) {
                Some(label) => (Some(label), r),
                None => (None, text),
            },
            None => (None, text),
        };
        let mut halves = right.splitn(2, |&b| b == b'/');
        let major = halves.next().unwrap_or(&[]).trim_ascii();
        let mut fields: Vec<&[u8]> = Vec::new();
        if let Some(rest) = halves.next() {
            for field in split_outside(rest, b',') {
                push(&mut fields, field, self.budget, at)?;
            }
        }
        if let Some((_, label)) = &left {
            checked_label(label, at)?;
        }
        match left {
            Some((FuncWord::F, label)) if major.eq_ignore_ascii_case(b"FEAT") => {
                self.feature(FeatureRole::Nominal, label, &fields, at)
            }
            Some((FuncWord::Fa, label)) if major.eq_ignore_ascii_case(b"FEAT") => {
                self.feature(FeatureRole::Actual, label, &fields, at)
            }
            Some((FuncWord::T, label)) if major.eq_ignore_ascii_case(b"TOL") => self.tolerance(label, &fields, at),
            Some((FuncWord::Ta, label)) if major.eq_ignore_ascii_case(b"TOL") => self.result(label, &fields, at),
            None if major.eq_ignore_ascii_case(b"UNITS") => self.units(&fields, at),
            None if major.eq_ignore_ascii_case(b"OUTPUT") => self.output(&fields, at),
            None if major.eq_ignore_ascii_case(b"FILNAM") => {
                let name = self.text(fields.first().copied().unwrap_or(&[]), at)?;
                self.table.metadata.insert("filnam".to_string(), name);
                Ok(())
            }
            _ => self.skip_upper(major, at),
        }
    }

    fn units(&mut self, fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let len_word = fields.first().copied().unwrap_or(&[]);
        let unit = if len_word.eq_ignore_ascii_case(b"MM") {
            LengthUnit::Mm
        } else if len_word.eq_ignore_ascii_case(b"CM") {
            LengthUnit::Cm
        } else if len_word.eq_ignore_ascii_case(b"M") || len_word.eq_ignore_ascii_case(b"METER") {
            LengthUnit::M
        } else if len_word.eq_ignore_ascii_case(b"INCH") {
            LengthUnit::In
        } else if len_word.eq_ignore_ascii_case(b"FEET") {
            LengthUnit::Ft
        } else {
            return Err(malformed(at, "dmo_unknown_length_unit"));
        };
        self.unit = Some(FileUnit::resolve(Some(unit), self.given)?);
        let ang_word = fields.get(1).copied().unwrap_or(&[]);
        self.angle = Some(if ang_word.eq_ignore_ascii_case(b"ANGDEC") {
            AngleUnit::Degree
        } else if ang_word.eq_ignore_ascii_case(b"ANGRAD") {
            AngleUnit::Radian
        } else if ang_word.eq_ignore_ascii_case(b"ANGDMS") {
            AngleUnit::Sexagesimal
        } else {
            return Err(malformed(at, "dmo_unknown_angle_unit"));
        });
        Ok(())
    }

    fn output(&mut self, fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let mut features = 0u32;
        let mut feature = None;
        let mut results = BTreeSet::new();
        for (word, label) in fields.iter().filter_map(|f| labelled(f)) {
            checked_label(label, at)?;
            self.budget.charge_alloc((label.len() as u64).saturating_add(64), at)?;
            match word {
                FuncWord::Fa => {
                    features = features.saturating_add(1);
                    feature = Some(Arc::new(self.text(label, at)?));
                }
                FuncWord::Ta => {
                    results.insert(label.to_vec());
                }
                FuncWord::F | FuncWord::T | FuncWord::Other => {}
            }
        }
        self.output = feature.filter(|_| features == 1).map(|f| (f, results));
        self.skip(b"OUTPUT", at)
    }

    fn feature(&mut self, role: FeatureRole, label: &[u8], fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let kind = fields.first().copied().unwrap_or(&[]);
        let second = fields.get(1).copied().unwrap_or(&[]);
        let is_inner = second.eq_ignore_ascii_case(b"INNER");
        let is_outer = second.eq_ignore_ascii_case(b"OUTER");
        let sided = is_inner || is_outer;
        // Words before `CART`, how many numbers follow it, and canonical kind label.
        let (words, numbers, shown): (usize, usize, &[u8]) = if kind.eq_ignore_ascii_case(b"POINT") {
            (1, 6, b"POINT")
        } else if kind.eq_ignore_ascii_case(b"PLANE") {
            (1, 6, b"PLANE")
        } else if kind.eq_ignore_ascii_case(b"CIRCLE") && sided {
            (2, 7, if is_inner { b"CIRCLE,INNER" } else { b"CIRCLE,OUTER" })
        } else if kind.eq_ignore_ascii_case(b"CYLNDR") && sided {
            (2, 7, if is_inner { b"CYLNDR,INNER" } else { b"CYLNDR,OUTER" })
        } else if kind.eq_ignore_ascii_case(b"LINE") && second.eq_ignore_ascii_case(b"UNBND") {
            (2, 9, b"LINE")
        } else {
            (0, 0, b"")
        };
        let cart_ok = fields.get(words).is_some_and(|w| w.eq_ignore_ascii_case(b"CART"));
        let values = fields.get(words + 1..).unwrap_or(&[]);
        if words == 0 || !cart_ok || values.len() != numbers {
            let prefix: &[u8] = if role == FeatureRole::Actual { b"FA()=FEAT/" } else { b"F()=FEAT/" };
            return self.skip_joined_upper(prefix, kind, at);
        }
        let mut v = [0.0; 9];
        for (slot, field) in v.iter_mut().zip(values) {
            *slot = number_at(field, at, "dmo_bad_real")?;
        }
        let [x, y, z, i, j, k, a, b, c] = v;
        let unit = self.unit()?;
        let mut lexical_values = BTreeMap::new();
        for (key, raw) in ["x", "y", "z", "i", "j", "k"].iter().zip(values.iter()) {
            insert_lexical(&mut lexical_values, key, raw, self.budget, at)?;
        }
        if numbers == 7 {
            if let Some(raw) = values.get(6) {
                insert_lexical(&mut lexical_values, "diameter", raw, self.budget, at)?;
            }
        } else if numbers == 9 {
            for (key, raw) in ["nx", "ny", "nz"].iter().zip(values.get(6..9).unwrap_or(&[]).iter()) {
                insert_lexical(&mut lexical_values, key, raw, self.budget, at)?;
            }
        }
        let feature = TranscribedFeature {
            label: self.text(label, at)?,
            kind: self.text(shown, at)?,
            role,
            position_m: unit.metres3([x, y, z], at)?,
            direction: Some([i, j, k]),
            normal: (numbers == 9).then_some([a, b, c]),
            diameter_m: if numbers == 7 { Some(unit.metres(a, at)?) } else { None },
            hits: Vec::new(),
            lexical_values,
        };
        if role == FeatureRole::Actual && !self.table.metadata.contains_key(ACTUAL_PARAMETERS) {
            let doubt = self.text(b"read like those of the nominal feature; no document says so for FA()", at)?;
            self.table.metadata.insert(ACTUAL_PARAMETERS.to_string(), doubt);
        }
        push(&mut self.table.features, feature, self.budget, at)
    }

    fn tolerance(&mut self, label: &[u8], fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let raw_kind = fields.first().copied().unwrap_or(&[]);
        let canon_kind = canonical_limit_kind(raw_kind);
        let limits = match canon_kind {
            Some(b"DIAM" | b"RAD" | b"WIDTH") => fields.get(1..).unwrap_or(&[]),
            Some(b"CORTOL") if coordinate_is_length(fields) => fields.get(2..).unwrap_or(&[]),
            _ => &[],
        };
        let pair = match limits {
            [lower_bytes, upper_bytes] => number(lower_bytes)
                .zip(number(upper_bytes))
                .filter(|(l, u)| l <= u)
                .map(|(l, u)| (l, u, *lower_bytes, *upper_bytes)),
            _ => None,
        };
        let (Some(kind), Some((lower, upper, lower_bytes, upper_bytes))) = (canon_kind, pair) else {
            // A label defined again no longer has its earlier limits.
            let earlier = self.limits.remove(label);
            self.replaced(earlier, at)?;
            return self.skip_joined_upper(b"T()=TOL/", raw_kind, at);
        };
        let unit = self.unit()?;
        let axis = coordinate_axis(kind, fields);
        let lower_raw = self.text(lower_bytes.trim_ascii(), at)?;
        let upper_raw = self.text(upper_bytes.trim_ascii(), at)?;
        let limits = Limits {
            kind,
            axis,
            lower: unit.metres(lower, at)?,
            upper: unit.metres(upper, at)?,
            lower_raw,
            upper_raw,
            used: false,
        };
        self.budget.charge_alloc((label.len() as u64).saturating_add(128), at)?;
        let earlier = self.limits.insert(label.to_vec(), limits);
        self.replaced(earlier, at)
    }

    /// Counts limits that were defined again before any result used them.
    fn replaced(&mut self, earlier: Option<Limits>, at: Position) -> Result<(), IoError> {
        match earlier {
            Some(l) if !l.used => self.skip_joined_upper(b"T()=TOL/", l.kind, at),
            _ => Ok(()),
        }
    }

    fn result(&mut self, label: &[u8], fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let raw_kind = fields.first().copied().unwrap_or(&[]);
        let is_pos = raw_kind.eq_ignore_ascii_case(b"POS");
        let is_cortol = raw_kind.eq_ignore_ascii_case(b"CORTOL");
        let mut quantity = if is_cortol && !coordinate_is_length(fields) {
            Quantity::Unknown
        } else if is_length_tolerance_kind(raw_kind) {
            Quantity::Length
        } else if (raw_kind.eq_ignore_ascii_case(b"ANGL") || raw_kind.eq_ignore_ascii_case(b"ANGLB"))
            && matches!(self.angle, Some(AngleUnit::Degree | AngleUnit::Radian))
        {
            Quantity::Angle
        } else {
            Quantity::Unknown
        };
        let mut reported = None;
        let mut reported_raw: Option<&[u8]> = None;
        let mut verdict = None;
        let mut extra = Vec::new();
        for field in fields.iter().skip(1) {
            if verdict.is_none() && (field.eq_ignore_ascii_case(b"INTOL") || field.eq_ignore_ascii_case(b"OUTOL")) {
                verdict = Some(self.text(field, at)?);
                continue;
            }
            if is_pos && reported.is_none() && (field.eq_ignore_ascii_case(b"2D") || field.eq_ignore_ascii_case(b"3D"))
            {
                let text = self.text(field, at)?;
                push(&mut extra, text, self.budget, at)?;
                continue;
            }
            // A field that begins like a number must be one.
            let numeric = field.first().is_some_and(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.'));
            if reported.is_none() && numeric && !(quantity == Quantity::Unknown && number(field).is_none()) {
                reported = Some(number_at(field, at, "dmo_bad_real")?);
                reported_raw = Some(*field);
                continue;
            }
            if field.eq_ignore_ascii_case(b"NAN")
                || field.eq_ignore_ascii_case(b"INF")
                || field.eq_ignore_ascii_case(b"INFINITY")
            {
                return Err(malformed(at, "dmo_bad_real"));
            }
            let text = self.text(field, at)?;
            push(&mut extra, text, self.budget, at)?;
        }
        let reported = match (reported, quantity) {
            (Some(v), Quantity::Length) => Some(self.unit()?.metres(v, at)?),
            (Some(v), Quantity::Angle) if self.angle == Some(AngleUnit::Degree) => Some(v.to_radians()),
            (v, _) => v,
        };
        // Limits are lengths: they belong to a result that is one, of the same type and coordinate.
        let axis = coordinate_axis(raw_kind, fields);
        let fits =
            |l: &&mut Limits| quantity == Quantity::Length && l.kind.eq_ignore_ascii_case(raw_kind) && l.axis == axis;
        let limits = if let Some(l) = self.limits.get_mut(label).filter(fits) {
            l.used = true;
            let alloc = (l.lower_raw.len() as u64).saturating_add(l.upper_raw.len() as u64).saturating_add(160);
            self.budget.charge_alloc(alloc, at)?;
            Some((l.lower, l.upper, l.lower_raw.clone(), l.upper_raw.clone()))
        } else {
            None
        };
        if limits.is_none() {
            if self.limits.contains_key(label) {
                self.skip(b"T()=TOL/ of another type or coordinate", at)?;
            }
            if reported.is_none() {
                quantity = Quantity::Unknown;
            }
        }
        let feature = match &self.output {
            Some((feature, results)) if results.contains(label) => Some(Arc::clone(feature)),
            _ => None,
        };
        let mut lexical_values = BTreeMap::new();
        if let Some(raw) = reported_raw {
            insert_lexical(&mut lexical_values, "reported", raw, self.budget, at)?;
        }
        let (lower_tol, upper_tol) = match limits {
            Some((lower, upper, lower_raw, upper_raw)) => {
                lexical_values.insert("lower_tol".to_string(), lower_raw);
                lexical_values.insert("upper_tol".to_string(), upper_raw);
                (Some(lower), Some(upper))
            }
            None => (None, None),
        };
        let row = TranscribedCharacteristic {
            id: self.text(label, at)?,
            kind: self.text_upper(raw_kind, at)?,
            feature,
            quantity,
            actual: None,
            reported,
            nominal: None,
            upper_tol,
            lower_tol,
            deviation: None,
            out_of_tol: None,
            verdict,
            extra,
            unit_hint: None,
            lexical_values,
        };
        push(&mut self.table.characteristics, row, self.budget, at)
    }
}
