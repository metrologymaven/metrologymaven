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

use crate::text::{end_of, malformed, number, number_at, push, tally, untrusted, Lines};
use crate::{
    DecodeOptions, DimFormat, FeatureRole, FileUnit, Quantity, TranscribedCharacteristic, TranscribedFeature,
    TranscribedTable,
};

fn is_comment(line: &[u8]) -> bool {
    line.trim_ascii_start().starts_with(b"$$")
}

/// What a `CORTOL` limits, in one spelling; empty for the other types.
fn coordinate_axis(kind: &[u8], fields: &[&[u8]]) -> Vec<u8> {
    let axis = fields.get(1).filter(|_| kind == b"CORTOL").map(|f| f.to_ascii_uppercase()).unwrap_or_default();
    if axis == b"RADIUS" {
        b"RADIAL".to_vec()
    } else {
        axis
    }
}

fn checked_label(label: &[u8], at: Position) -> Result<(), IoError> {
    if label.len() > MAX_LABEL {
        return Err(malformed(at, "dmo_label_too_long"));
    }
    Ok(())
}

/// Whether a `CORTOL` limits a length: the word after it can also be `ANGLE`.
fn coordinate_is_length(fields: &[&[u8]]) -> bool {
    let axis = fields.get(1).map(|f| f.to_ascii_uppercase()).unwrap_or_default();
    matches!(axis.as_slice(), b"XAXIS" | b"YAXIS" | b"ZAXIS" | b"RADIAL" | b"RADIUS")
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

/// `FA(NAME)` split into its upper-case function word and the label as written.
fn labelled(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let open = text.iter().position(|&b| b == b'(')?;
    let label = text.get(open + 1..)?.strip_suffix(b")")?.trim_ascii();
    let word = text.get(..open)?.trim_ascii();
    // The longest function word has two letters.
    if word.is_empty() || word.len() > 2 || label.is_empty() {
        return None;
    }
    Some((word.to_ascii_uppercase(), label))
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
    kind: Vec<u8>,
    /// The coordinate a `CORTOL` limits, empty for the other types.
    axis: Vec<u8>,
    lower: f64,
    upper: f64,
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
        if line.bytes.trim_ascii().is_empty() || is_comment(line.bytes) {
            continue;
        }
        if ended {
            return Err(malformed(line.at, "dmo_text_after_endfil"));
        }
        reader.budget.charge_elements(1, line.at)?;
        let mut joined = Vec::new();
        let mut part = line.bytes.trim_ascii();
        // One `$` at the end of a line continues the statement on the next.
        while let Some(head) = part.strip_suffix(b"$") {
            for b in head {
                push(&mut joined, *b, reader.budget, line.at)?;
            }
            part = lines.next().ok_or(truncated.clone())?.bytes.trim_ascii();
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
        tally(&mut reader.table.skipped, &joined_name(b"T()=TOL/", &limits.kind), reader.budget, end)?;
    }
    Ok(reader.table)
}

fn joined_name(prefix: &[u8], word: &[u8]) -> Vec<u8> {
    prefix.iter().chain(word.iter().take(64)).copied().collect()
}

impl Reader<'_> {
    fn skip(&mut self, name: &[u8], at: Position) -> Result<(), IoError> {
        tally(&mut self.table.skipped, name, self.budget, at)
    }

    fn text(&mut self, v: &[u8], at: Position) -> Result<UntrustedText, IoError> {
        untrusted(v, self.budget, at)
    }

    fn unit(&self) -> Result<FileUnit, IoError> {
        self.unit.map_or_else(|| FileUnit::resolve(None, self.given), Ok)
    }

    fn statement(&mut self, text: &[u8], at: Position) -> Result<(), IoError> {
        let mut sides = split_outside(text, b'=');
        let (left, right) = match (sides.next(), sides.next()) {
            (Some(l), Some(_)) => {
                // Keep a later `=` on the right-hand side.
                let start = text.iter().position(|&b| b == b'=').unwrap_or(0);
                match labelled(l) {
                    Some(label) => (Some(label), text.get(start + 1..).unwrap_or(&[]).trim_ascii()),
                    None => (None, text),
                }
            }
            _ => (None, text),
        };
        let mut halves = right.splitn(2, |&b| b == b'/');
        let major = halves.next().unwrap_or(&[]).trim_ascii().to_ascii_uppercase();
        let mut fields: Vec<&[u8]> = Vec::new();
        if let Some(rest) = halves.next() {
            for field in split_outside(rest, b',') {
                push(&mut fields, field, self.budget, at)?;
            }
        }
        if let Some((_, label)) = &left {
            checked_label(label, at)?;
        }
        match (left, major.as_slice()) {
            (Some((word, label)), b"FEAT") if word == b"F" => self.feature(FeatureRole::Nominal, label, &fields, at),
            (Some((word, label)), b"FEAT") if word == b"FA" => self.feature(FeatureRole::Actual, label, &fields, at),
            (Some((word, label)), b"TOL") if word == b"T" => self.tolerance(label, &fields, at),
            (Some((word, label)), b"TOL") if word == b"TA" => self.result(label, &fields, at),
            (None, b"UNITS") => self.units(&fields, at),
            (None, b"OUTPUT") => self.output(&fields, at),
            (None, b"FILNAM") => {
                let name = self.text(fields.first().copied().unwrap_or(&[]), at)?;
                self.table.metadata.insert("filnam".to_string(), name);
                Ok(())
            }
            _ => self.skip(&major, at),
        }
    }

    fn units(&mut self, fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let word = |i: usize| fields.get(i).map(|f| f.to_ascii_uppercase()).unwrap_or_default();
        let unit = match word(0).as_slice() {
            b"MM" => LengthUnit::Mm,
            b"CM" => LengthUnit::Cm,
            b"M" | b"METER" => LengthUnit::M,
            b"INCH" => LengthUnit::In,
            b"FEET" => LengthUnit::Ft,
            _ => return Err(malformed(at, "dmo_unknown_length_unit")),
        };
        self.unit = Some(FileUnit::resolve(Some(unit), self.given)?);
        self.angle = Some(match word(1).as_slice() {
            b"ANGDEC" => AngleUnit::Degree,
            b"ANGRAD" => AngleUnit::Radian,
            b"ANGDMS" => AngleUnit::Sexagesimal,
            _ => return Err(malformed(at, "dmo_unknown_angle_unit")),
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
            match word.as_slice() {
                b"FA" => {
                    features = features.saturating_add(1);
                    feature = Some(Arc::new(self.text(label, at)?));
                }
                b"TA" => {
                    results.insert(label.to_vec());
                }
                _ => {}
            }
        }
        self.output = feature.filter(|_| features == 1).map(|f| (f, results));
        self.skip(b"OUTPUT", at)
    }

    fn feature(&mut self, role: FeatureRole, label: &[u8], fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let kind = fields.first().map(|f| f.to_ascii_uppercase()).unwrap_or_default();
        let word = |i: usize| fields.get(i).map(|f| f.to_ascii_uppercase()).unwrap_or_default();
        // Words before `CART`, and how many numbers follow it.
        let sided = matches!(word(1).as_slice(), b"INNER" | b"OUTER");
        let (words, numbers) = match kind.as_slice() {
            b"POINT" | b"PLANE" => (1usize, 6usize),
            b"CIRCLE" | b"CYLNDR" if sided => (2, 7),
            b"LINE" if word(1) == b"UNBND" => (2, 9),
            _ => (0, 0),
        };
        let values = fields.get(words + 1..).unwrap_or(&[]);
        if words == 0 || word(words) != b"CART" || values.len() != numbers {
            let prefix: &[u8] = if role == FeatureRole::Actual { b"FA()=FEAT/" } else { b"F()=FEAT/" };
            return self.skip(&joined_name(prefix, &kind), at);
        }
        let mut v = [0.0; 9];
        for (slot, field) in v.iter_mut().zip(values) {
            *slot = number_at(field, at, "dmo_bad_real")?;
        }
        let [x, y, z, i, j, k, a, b, c] = v;
        let unit = self.unit()?;
        let mut shown = kind.clone();
        if sided && words == 2 {
            shown.push(b',');
            shown.extend_from_slice(&word(1));
        }
        let feature = TranscribedFeature {
            label: self.text(label, at)?,
            kind: self.text(&shown, at)?,
            role,
            position_m: unit.metres3([x, y, z], at)?,
            direction: Some([i, j, k]),
            normal: (numbers == 9).then_some([a, b, c]),
            diameter_m: if numbers == 7 { Some(unit.metres(a, at)?) } else { None },
            hits: Vec::new(),
        };
        if role == FeatureRole::Actual && !self.table.metadata.contains_key(ACTUAL_PARAMETERS) {
            let doubt = self.text(b"read like those of the nominal feature; no document says so for FA()", at)?;
            self.table.metadata.insert(ACTUAL_PARAMETERS.to_string(), doubt);
        }
        push(&mut self.table.features, feature, self.budget, at)
    }

    fn tolerance(&mut self, label: &[u8], fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let kind = fields.first().map(|f| f.to_ascii_uppercase()).unwrap_or_default();
        let limits = match kind.as_slice() {
            b"DIAM" | b"RAD" | b"WIDTH" => fields.get(1..).unwrap_or(&[]),
            b"CORTOL" if coordinate_is_length(fields) => fields.get(2..).unwrap_or(&[]),
            _ => &[],
        };
        let pair = match limits {
            [lower, upper] => number(lower).zip(number(upper)).filter(|(l, u)| l <= u),
            _ => None,
        };
        let Some((lower, upper)) = pair else {
            // A label defined again no longer has its earlier limits.
            let earlier = self.limits.remove(label);
            self.replaced(earlier, at)?;
            return self.skip(&joined_name(b"T()=TOL/", &kind), at);
        };
        let unit = self.unit()?;
        let axis = coordinate_axis(&kind, fields);
        let limits = Limits { kind, axis, lower: unit.metres(lower, at)?, upper: unit.metres(upper, at)?, used: false };
        self.budget.charge_alloc((label.len() as u64).saturating_add(128), at)?;
        let earlier = self.limits.insert(label.to_vec(), limits);
        self.replaced(earlier, at)
    }

    /// Counts limits that were defined again before any result used them.
    fn replaced(&mut self, earlier: Option<Limits>, at: Position) -> Result<(), IoError> {
        match earlier {
            Some(l) if !l.used => self.skip(&joined_name(b"T()=TOL/", &l.kind), at),
            _ => Ok(()),
        }
    }

    fn result(&mut self, label: &[u8], fields: &[&[u8]], at: Position) -> Result<(), IoError> {
        let kind = fields.first().map(|f| f.to_ascii_uppercase()).unwrap_or_default();
        let mut quantity = match kind.as_slice() {
            b"CORTOL" if !coordinate_is_length(fields) => Quantity::Unknown,
            b"DIAM" | b"RAD" | b"WIDTH" | b"CORTOL" | b"DISTB" | b"FLAT" | b"STRGHT" | b"CIRLTY" | b"CYLCTY"
            | b"CONCEN" | b"POS" | b"PARLEL" | b"PERP" | b"PROFL" | b"PROFP" | b"PROFS" | b"CRNOUT" | b"TRNOUT" => {
                Quantity::Length
            }
            b"ANGL" | b"ANGLB" if matches!(self.angle, Some(AngleUnit::Degree | AngleUnit::Radian)) => Quantity::Angle,
            _ => Quantity::Unknown,
        };
        let mut reported = None;
        let mut verdict = None;
        let mut extra = Vec::new();
        for field in fields.iter().skip(1) {
            let upper = field.to_ascii_uppercase();
            if verdict.is_none() && matches!(upper.as_slice(), b"INTOL" | b"OUTOL") {
                verdict = Some(self.text(field, at)?);
                continue;
            }
            if kind == b"POS" && reported.is_none() && matches!(upper.as_slice(), b"2D" | b"3D") {
                let text = self.text(field, at)?;
                push(&mut extra, text, self.budget, at)?;
                continue;
            }
            // A field that begins like a number must be one.
            let numeric = field.first().is_some_and(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.'));
            if reported.is_none() && numeric && !(quantity == Quantity::Unknown && number(field).is_none()) {
                reported = Some(number_at(field, at, "dmo_bad_real")?);
                continue;
            }
            if matches!(upper.as_slice(), b"NAN" | b"INF" | b"INFINITY") {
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
        let axis = coordinate_axis(&kind, fields);
        let fits = |l: &&mut Limits| quantity == Quantity::Length && l.kind == kind && l.axis == axis;
        let limits = self.limits.get_mut(label).filter(fits).map(|l| {
            l.used = true;
            (l.lower, l.upper)
        });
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
        let row = TranscribedCharacteristic {
            id: self.text(label, at)?,
            kind: self.text(&kind, at)?,
            feature,
            quantity,
            actual: None,
            reported,
            nominal: None,
            upper_tol: limits.map(|(_, upper)| upper),
            lower_tol: limits.map(|(lower, _)| lower),
            deviation: None,
            out_of_tol: None,
            verdict,
            extra,
            unit_hint: None,
        };
        push(&mut self.table.characteristics, row, self.budget, at)
    }
}
