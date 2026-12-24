//! VDA-FS (`DIN 66301`), versions 1.0 and 2.0: `POINT`, `PSET`, `MDI`, `CIRCLE`, `CURVE` and
//! `SURF`.
//!
//! # Documents
//!
//! - TRANSCAT PLM, "VDAFS PROCESSOR V 1.7.1 for CATIA V5", user manual, appendices 3.1 "VDAFS
//!   format" and 3.2 "Syntax of VDAFS format",
//!   <https://silo.tips/download/for-catia-v5-text-version-29-apr-08-321-pm>: lines, names,
//!   statements and the parameter list of every element.
//! - Kernforschungszentrum Karlsruhe, report KfK 4916, "VDAFS-STEP-Konvertierung", section 2.1,
//!   <https://publikationen.bibliothek.kit.edu/270031180/7707471>: segments and patches are
//!   monomials over a local parameter from 0 to 1.
//!
//! # Reading
//!
//! - **Lines** have at most 80 columns; columns 73 to 80 are a number that must increase. A
//!   line without it is read and noted, since the number is all that shows a lost line.
//! - **Unit.** The format declares none, so the caller gives it
//!   ([`DecodeOptions::length_unit`]); millimetres are usual `[unverified]` but never assumed.
//! - **Reals** must have a decimal point; the document calls anything else an error.
//! - **Surface coefficients.** The power of the first parameter counts fastest. The document
//!   does not say it; its sample file does (a `CONS` on a bilinear `SURF` with its `CURVE`
//!   agree only this way).
//! - **Patch order.** Whether the first or the second parameter counts fastest over the
//!   patches of a surface with several in both directions is `[unverified]`. Such a surface is
//!   read in the order in which neighbouring patches meet; if neither or both orders meet, it
//!   is counted as skipped with a note.
//! - **Circles** whose two axis vectors are not orthonormal within [`AXES_TOLERANCE`] are
//!   counted and noted.
//! - **Counted, not read** ([`GeometrySet::skipped`]): `CONS`, `FACE`, `TOP`, `GROUP`, `TMAT`,
//!   `TLIST` and unknown elements. Surfaces are therefore untrimmed, and a transformation list
//!   is not applied to the elements it names (noted).

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position};

use crate::geometry::{CurveSegment, SurfacePatch};
use crate::text::{end_of, malformed, number, push, tally, unsigned, untrusted, Lines};
use crate::{DecodeOptions, DimFormat, FileUnit, GeomEntity, GeomShape, GeometrySet};

/// Largest deviation of a circle's axis vectors from orthonormal.
pub const AXES_TOLERANCE: f64 = 1e-5;

/// Columns 1 to 72 hold the text, 73 to 80 the sequence number.
const TEXT_COLUMNS: usize = 72;
const COLUMNS: usize = 80;

/// The number of header lines if `line` is `name = HEADER / n`.
pub(crate) fn header_line_count(line: &[u8]) -> Option<u64> {
    let text = line.get(..TEXT_COLUMNS).unwrap_or(line);
    let mut sides = text.splitn(2, |&b| b == b'=');
    let name = sides.next()?.trim_ascii();
    let mut rest = sides.next()?.splitn(2, |&b| b == b'/');
    if !is_name(name) || rest.next()?.trim_ascii() != b"HEADER" {
        return None;
    }
    unsigned(rest.next()?.trim_ascii())
}

fn is_name(word: &[u8]) -> bool {
    word.len() <= 8
        && word.first().is_some_and(u8::is_ascii_uppercase)
        && word.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

#[derive(Clone, Copy, PartialEq)]
enum Token<'a> {
    Word(&'a [u8]),
    Equals,
    Slash,
    Comma,
}

/// The statement text of the file as tokens; checks columns and sequence numbers.
struct Tokens<'a> {
    lines: Lines<'a>,
    text: &'a [u8],
    at: Position,
    sequence: Option<u64>,
    unnumbered: u64,
    peeked: Option<(Token<'a>, Position)>,
    end: Position,
}

impl<'a> Tokens<'a> {
    /// The text columns of the next line.
    fn line(&mut self) -> Result<Option<(&'a [u8], Position)>, IoError> {
        let Some(line) = self.lines.next() else { return Ok(None) };
        if line.bytes.len() > COLUMNS {
            return Err(malformed(line.at, "vda_line_too_long"));
        }
        let number = line.bytes.get(TEXT_COLUMNS..).unwrap_or(&[]).trim_ascii();
        if number.is_empty() {
            self.unnumbered += u64::from(!line.bytes.trim_ascii().is_empty());
        } else {
            let n = unsigned(number).ok_or(malformed(line.at, "vda_bad_sequence_number"))?;
            if self.sequence.is_some_and(|last| n <= last) {
                return Err(malformed(line.at, "vda_sequence_not_increasing"));
            }
            self.sequence = Some(n);
        }
        Ok(Some((line.bytes.get(..TEXT_COLUMNS).unwrap_or(line.bytes), line.at)))
    }

    fn next(&mut self) -> Result<Option<(Token<'a>, Position)>, IoError> {
        if let Some(t) = self.peeked.take() {
            return Ok(Some(t));
        }
        loop {
            self.text = self.text.trim_ascii_start();
            if let Some(first) = self.text.first() {
                let single = match first {
                    b'=' => Some(Token::Equals),
                    b'/' => Some(Token::Slash),
                    b',' => Some(Token::Comma),
                    _ => None,
                };
                let len = match single {
                    Some(_) => 1,
                    None => self
                        .text
                        .iter()
                        .position(|b| b.is_ascii_whitespace() || matches!(b, b'=' | b'/' | b','))
                        .unwrap_or(self.text.len()),
                };
                let (word, rest) = self.text.split_at_checked(len).unwrap_or((self.text, &[]));
                self.text = rest;
                return Ok(Some((single.unwrap_or(Token::Word(word)), self.at)));
            }
            let Some((text, at)) = self.line()? else { return Ok(None) };
            self.at = at;
            self.text = if text.starts_with(b"$$") { &[] } else { text };
        }
    }

    fn expect(&mut self) -> Result<(Token<'a>, Position), IoError> {
        self.next()?.ok_or(IoError::TruncatedFile { at: self.end })
    }

    /// The next parameter of a statement whose separator before it is `before`.
    fn parameter(&mut self, before: Token<'static>) -> Result<(&'a [u8], Position), IoError> {
        let (separator, at) = self.expect()?;
        if separator != before {
            return Err(malformed(at, "vda_missing_parameter"));
        }
        match self.expect()? {
            (Token::Word(w), at) => Ok((w, at)),
            (_, at) => Err(malformed(at, "vda_missing_parameter")),
        }
    }

    fn count(&mut self, before: Token<'static>, budget: &mut Budget) -> Result<u32, IoError> {
        let (word, at) = self.parameter(before)?;
        let n = unsigned(word).and_then(|n| u32::try_from(n).ok()).ok_or(malformed(at, "vda_bad_count"))?;
        budget.charge_elements(u64::from(n), at)?;
        Ok(n)
    }

    fn positive(&mut self, before: Token<'static>, budget: &mut Budget) -> Result<u32, IoError> {
        let n = self.count(before, budget)?;
        if n == 0 {
            return Err(malformed(self.at, "vda_bad_count"));
        }
        Ok(n)
    }

    fn real(&mut self, before: Token<'static>) -> Result<(f64, Position), IoError> {
        let (word, at) = self.parameter(before)?;
        if !word.contains(&b'.') {
            return Err(malformed(at, "vda_real_without_point"));
        }
        Ok((number(word).ok_or(malformed(at, "vda_bad_real"))?, at))
    }

    fn vector(&mut self, before: Token<'static>) -> Result<([f64; 3], Position), IoError> {
        let (x, at) = self.real(before)?;
        Ok(([x, self.real(Token::Comma)?.0, self.real(Token::Comma)?.0], at))
    }

    /// `n + 1` increasing parameter values.
    fn borders(&mut self, n: u32, budget: &mut Budget) -> Result<Vec<f64>, IoError> {
        let mut out: Vec<f64> = Vec::new();
        for _ in 0..=n {
            let (v, at) = self.real(Token::Comma)?;
            if out.last().is_some_and(|last| *last >= v) {
                return Err(malformed(at, "vda_parameter_values_not_increasing"));
            }
            push(&mut out, v, budget, at)?;
        }
        Ok(out)
    }

    /// All X, then all Y, then all Z of `n` coefficients, in metres.
    fn coefficients(&mut self, n: u64, unit: FileUnit, budget: &mut Budget) -> Result<Vec<[f64; 3]>, IoError> {
        let mut out: Vec<[f64; 3]> = Vec::new();
        for _ in 0..n {
            let (x, at) = self.real(Token::Comma)?;
            push(&mut out, [unit.metres(x, at)?, 0.0, 0.0], budget, at)?;
        }
        for c in &mut out {
            let (y, at) = self.real(Token::Comma)?;
            let [_, slot, _] = c;
            *slot = unit.metres(y, at)?;
        }
        for c in &mut out {
            let (z, at) = self.real(Token::Comma)?;
            let [_, _, slot] = c;
            *slot = unit.metres(z, at)?;
        }
        Ok(out)
    }

    /// Passes over the parameters of an element that is not read.
    fn skip_parameters(&mut self) -> Result<(), IoError> {
        while let Some((token, at)) = self.next()? {
            if !matches!(token, Token::Slash | Token::Comma) {
                self.peeked = Some((token, at));
                return Ok(());
            }
            match self.expect()? {
                (Token::Word(_), _) => {}
                (_, at) => return Err(malformed(at, "vda_missing_parameter")),
            }
        }
        Ok(())
    }
}

/// Parses a VDA-FS file.
pub fn parse_vda_fs(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<GeometrySet, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let mut tokens = Tokens {
        lines: Lines::new(bytes),
        text: &[],
        at: Position::byte(0),
        sequence: None,
        unnumbered: 0,
        peeked: None,
        end: end_of(bytes),
    };
    let truncated = IoError::TruncatedFile { at: end_of(bytes) };

    let (first, at) = tokens.line()?.ok_or(truncated.clone())?;
    let header_lines = header_line_count(first).filter(|n| *n > 19).ok_or(malformed(at, "vda_bad_header"))?;
    let file_name = first.split(|&b| b == b'=').next().unwrap_or(&[]).trim_ascii();
    let unit = FileUnit::resolve(None, options.length_unit)?;
    let mut set = GeometrySet {
        format: DimFormat::VdaFs,
        unit,
        entities: Vec::new(),
        skipped: BTreeMap::new(),
        notes: BTreeMap::new(),
        metadata: BTreeMap::new(),
    };
    budget.charge_elements(header_lines, at)?;
    let mut header = Vec::new();
    for _ in 0..header_lines {
        let (text, at) = tokens.line()?.ok_or(truncated.clone())?;
        for b in text.trim_ascii_end().iter().chain(b"\n") {
            push(&mut header, *b, budget, at)?;
        }
    }
    set.metadata.insert("name".to_string(), untrusted(file_name, budget, at)?);
    set.metadata.insert("header".to_string(), untrusted(&header, budget, at)?);

    let mut open_set: Option<&[u8]> = None;
    loop {
        let (name, at) = match tokens.expect()? {
            (Token::Word(w), at) if is_name(w) => (w, at),
            (_, at) => return Err(malformed(at, "vda_expected_element_name")),
        };
        if tokens.expect()?.0 != Token::Equals {
            return Err(malformed(at, "vda_expected_equals"));
        }
        let Token::Word(kind) = tokens.expect()?.0 else {
            return Err(malformed(at, "vda_expected_element_type"));
        };
        budget.charge_elements(1, at)?;
        match kind {
            b"END" => {
                if name != file_name {
                    return Err(malformed(at, "vda_end_name_differs"));
                }
                if open_set.is_some() {
                    return Err(malformed(at, "vda_set_not_ended"));
                }
                break;
            }
            b"BEGINSET" => {
                if open_set.replace(name).is_some() {
                    return Err(malformed(at, "vda_nested_set"));
                }
            }
            b"ENDSET" => {
                if open_set.take() != Some(name) {
                    return Err(malformed(at, "vda_end_name_differs"));
                }
            }
            _ => {
                let shape = element(kind, &mut tokens, &mut set, budget)?;
                if let Some(shape) = shape {
                    let name = Some(untrusted(name, budget, at)?);
                    let group = open_set.map(|g| untrusted(g, budget, at)).transpose()?;
                    push(&mut set.entities, GeomEntity { name, group, shape }, budget, at)?;
                } else {
                    tally(&mut set.skipped, kind, budget, at)?;
                }
            }
        }
    }
    if let Some((_, at)) = tokens.next()? {
        return Err(malformed(at, "vda_text_after_end"));
    }
    if tokens.unnumbered > 0 {
        set.notes.insert("line_without_sequence_number", tokens.unnumbered);
    }
    Ok(set)
}

/// Reads the parameters of one element; `None` if it is counted instead.
fn element(
    kind: &[u8],
    tokens: &mut Tokens<'_>,
    set: &mut GeometrySet,
    budget: &mut Budget,
) -> Result<Option<GeomShape>, IoError> {
    const FIRST: Token<'static> = Token::Slash;
    const NEXT: Token<'static> = Token::Comma;
    let unit = set.unit;
    Ok(Some(match kind {
        b"POINT" => {
            let (p, at) = tokens.vector(FIRST)?;
            GeomShape::Point(unit.metres3(p, at)?)
        }
        b"PSET" => {
            let n = tokens.count(FIRST, budget)?;
            let mut out = Vec::new();
            for _ in 0..n {
                let (p, at) = tokens.vector(NEXT)?;
                push(&mut out, unit.metres3(p, at)?, budget, at)?;
            }
            GeomShape::PointSequence(out)
        }
        b"MDI" => {
            let n = tokens.count(FIRST, budget)?;
            let mut out = Vec::new();
            for _ in 0..n {
                let (p, at) = tokens.vector(NEXT)?;
                let (v, _) = tokens.vector(NEXT)?;
                push(&mut out, (unit.metres3(p, at)?, v), budget, at)?;
            }
            GeomShape::PointVectorSequence(out)
        }
        b"CIRCLE" => {
            let (center, at) = tokens.vector(FIRST)?;
            let (radius, _) = tokens.real(NEXT)?;
            let (v, _) = tokens.vector(NEXT)?;
            let (w, _) = tokens.vector(NEXT)?;
            let (start, _) = tokens.real(NEXT)?;
            let (end, _) = tokens.real(NEXT)?;
            if radius <= 0.0 {
                return Err(malformed(at, "vda_bad_radius"));
            }
            let dot = |[a, b, c]: [f64; 3], [p, q, r]: [f64; 3]| a * p + b * q + c * r;
            let off = [dot(v, v) - 1.0, dot(w, w) - 1.0, dot(v, w)];
            if !off.iter().all(|d| d.abs() <= AXES_TOLERANCE) {
                set.note("circle_axes_not_orthonormal");
                return Ok(None);
            }
            GeomShape::Arc {
                center_m: unit.metres3(center, at)?,
                radius_m: unit.metres(radius, at)?,
                x_axis: v,
                y_axis: w,
                start_rad: start.to_radians(),
                end_rad: end.to_radians(),
            }
        }
        b"CURVE" => {
            let n = tokens.positive(FIRST, budget)?;
            let params = tokens.borders(n, budget)?;
            let mut segments = Vec::new();
            for _ in 0..n {
                let order = tokens.positive(NEXT, budget)?;
                let coefficients_m = tokens.coefficients(u64::from(order), unit, budget)?;
                push(&mut segments, CurveSegment { coefficients_m }, budget, tokens.at)?;
            }
            GeomShape::PolynomialCurve { params, segments }
        }
        b"SURF" => {
            let nu = tokens.positive(FIRST, budget)?;
            let nv = tokens.positive(NEXT, budget)?;
            let params_u = tokens.borders(nu, budget)?;
            let params_v = tokens.borders(nv, budget)?;
            let mut patches = Vec::new();
            for _ in 0..u64::from(nu) * u64::from(nv) {
                let order_u = tokens.positive(NEXT, budget)?;
                let order_v = tokens.positive(NEXT, budget)?;
                let size = u64::from(order_u) * u64::from(order_v);
                budget.charge_elements(size, tokens.at)?;
                let coefficients_m = tokens.coefficients(size, unit, budget)?;
                push(&mut patches, SurfacePatch { order_u, order_v, coefficients_m }, budget, tokens.at)?;
            }
            if nu > 1 && nv > 1 {
                match first_direction_fastest(&patches, nu as usize, nv as usize) {
                    Some(true) => {}
                    Some(false) => patches = transposed(patches, nu as usize, nv as usize, budget, tokens.at)?,
                    None => {
                        set.note("surface_patch_order_unclear");
                        return Ok(None);
                    }
                }
            }
            GeomShape::PolynomialSurface { params_u, params_v, patches }
        }
        _ => {
            if kind == b"TLIST" {
                set.note("transformation_list_not_applied");
            }
            tokens.skip_parameters()?;
            return Ok(None);
        }
    }))
}

/// The patch's point at a corner of its parameter square.
fn corner(patch: &SurfacePatch, u: bool, v: bool) -> [f64; 3] {
    let order_u = (patch.order_u as usize).max(1);
    let mut out = [0.0; 3];
    for (k, c) in patch.coefficients_m.iter().enumerate() {
        if (u || k % order_u == 0) && (v || k / order_u == 0) {
            for (slot, x) in out.iter_mut().zip(c) {
                *slot += x;
            }
        }
    }
    out
}

/// The largest gap between corners of neighbouring patches, `index(i, j)` being the place of
/// patch `i` in the first and `j` in the second direction.
fn largest_gap(patches: &[SurfacePatch], nu: usize, nv: usize, index: impl Fn(usize, usize) -> usize) -> Option<f64> {
    let mut gap = 0.0f64;
    let mut meet = |a: [f64; 3], b: [f64; 3]| {
        for (p, q) in a.iter().zip(b) {
            let d = (p - q).abs();
            // A NaN counts as an open gap.
            if !matches!(d.partial_cmp(&gap), Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)) {
                gap = if d.is_nan() { f64::INFINITY } else { d };
            }
        }
    };
    for j in 0..nv {
        for i in 0..nu {
            let here = patches.get(index(i, j))?;
            if i + 1 < nu {
                let next = patches.get(index(i + 1, j))?;
                meet(corner(here, true, false), corner(next, false, false));
                meet(corner(here, true, true), corner(next, false, true));
            }
            if j + 1 < nv {
                let next = patches.get(index(i, j + 1))?;
                meet(corner(here, false, true), corner(next, false, false));
                meet(corner(here, true, true), corner(next, true, false));
            }
        }
    }
    Some(gap)
}

/// In which order neighbouring patches meet: one order must close at least a hundred times
/// better than the other.
fn first_direction_fastest(patches: &[SurfacePatch], nu: usize, nv: usize) -> Option<bool> {
    let first = largest_gap(patches, nu, nv, |i, j| i + j * nu)?;
    let second = largest_gap(patches, nu, nv, |i, j| i * nv + j)?;
    if first * 100.0 < second {
        Some(true)
    } else if second * 100.0 < first {
        Some(false)
    } else {
        None
    }
}

fn transposed(
    patches: Vec<SurfacePatch>,
    nu: usize,
    nv: usize,
    budget: &mut Budget,
    at: Position,
) -> Result<Vec<SurfacePatch>, IoError> {
    let mut slots: Vec<Option<SurfacePatch>> = Vec::new();
    for p in patches {
        push(&mut slots, Some(p), budget, at)?;
    }
    let mut out = Vec::new();
    for j in 0..nv {
        for i in 0..nu {
            let patch = slots.get_mut(i * nv + j).and_then(Option::take);
            push(&mut out, patch.ok_or(malformed(at, "vda_missing_patch"))?, budget, at)?;
        }
    }
    Ok(out)
}
