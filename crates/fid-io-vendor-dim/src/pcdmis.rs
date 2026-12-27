//! Hexagon PC-DMIS "Generic" text export: comma-separated features, hits and dimensions.
//!
//! # Documents
//!
//! - Hexagon, PC-DMIS Help Center, "Exporting to a Generic Text File",
//!   <https://docs.hexagonmi.com/pcdmis/2020.1/en/helpcenter/mergedprojects/core/05_file_adv_topics/Exporting_to_a_Generic_Text_File.htm>:
//!   the three kinds of line and an example of each.
//! - Hexagon, PC-DMIS Help Center, "Location Axes",
//!   <https://docs.hexagonmi.com/pcdmis/2019.1/en/helpcenter/mergedProjects/core/24_report_topics/Location_Axes.htm>:
//!   what an axis letter means.
//! - Hexagon, PC-DMIS Help Center, "Edit Text Reporting",
//!   <https://docs.hexagonmi.com/pcdmis/2021.2/en/helpcenter/mergedProjects/core/reporting/Edit_Text_Reporting.htm>:
//!   the lower limit is the nominal value minus "Minus Tol".
//! - Hexagon, PC-DMIS Help Center, "Minus Tols Show Negative" and "Positive Reporting",
//!   `https://docs.hexagonmi.com/pcdmis/2019.1/en/helpcenter/mergedProjects/core/06_pref_topics/`
//!   `Minus_Tols_Show_Negative.htm` and `Positive_Reporting.htm`: two display settings that
//!   change signs.
//!
//! # Reading
//!
//! - **Unit.** The export names none, so the caller gives it ([`DecodeOptions::length_unit`]).
//! - **Axes** `X`, `Y`, `Z`, `D`, `R`, `L` and `H` are lengths. `A` is an angle whose unit the
//!   documents leave open, and every other letter may be one or an area; their numbers stay as
//!   written with [`Quantity::Unknown`].
//! - **Minus tolerance.** The setting "Minus Tols Show Negative" is off by default. Off, 0.2 is
//!   a limit 0.2 below the nominal value and -0.2 one above it; on, it is the other way round,
//!   and the export does not say which holds. A negative number is therefore refused. A
//!   positive one is read by the default, which is also what the export's own example shows;
//!   the metadata entry `minus_tolerance` says so.
//! - **Signs.** "Positive Reporting" can turn the signs of nominal and measured values on the
//!   negative side of the origin, or of deviations alone, and swaps the tolerances with them.
//!   The export does not show it, so it cannot be detected; the metadata entry `signs` says so.
//! - **Deviation and out-of-tolerance** are the file's own numbers.
//! - Feature lines are documented with a diameter only. A line without it, or of any other
//!   form, is counted in [`TranscribedTable::skipped`].
//! - The export has no end mark: a file cut between two lines cannot be told from a whole one.
//!
//! PC-DMIS's XML export and its statistics files (`XSTATS11.TMP`, `.stats`) have no public
//! layout and stay [`DimFormat::PcDmisStats`], recognised and refused.

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, Position, UntrustedText};

use crate::text::{end_of, insert_lexical, malformed, number, number_at, push, tally, untrusted, Lines};
use crate::{
    DecodeOptions, DimFormat, FeatureRole, FileUnit, Quantity, TranscribedCharacteristic, TranscribedFeature,
    TranscribedTable,
};

fn first_field(line: &[u8]) -> &[u8] {
    line.split(|&b| b == b',').next().unwrap_or(&[]).trim_ascii()
}

/// `POS7 AX:X` split into label and axis letters.
fn dimension_label(field: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = field.windows(3).rposition(|w| w == b"AX:")?;
    let axis = field.get(at + 3..)?.trim_ascii();
    let label = field.get(..at)?.trim_ascii();
    (!label.is_empty() && !axis.is_empty() && axis.len() <= 4 && axis.iter().all(u8::is_ascii_alphanumeric))
        .then_some((label, axis))
}

/// `BORE HITS` without its last word.
fn hits_label(field: &[u8]) -> Option<&[u8]> {
    let label = field.strip_suffix(b"HITS")?;
    (label.ends_with(b" ") && !label.trim_ascii().is_empty()).then(|| label.trim_ascii())
}

/// True if the first line is a dimension line, or a feature line with its hits below it.
pub(crate) fn looks_like_generic_export(head: &[u8]) -> bool {
    let mut lines = Lines::new(head).map(|l| l.bytes.trim_ascii()).filter(|l| !l.is_empty());
    let Some(first) = lines.next() else { return false };
    let numbers = |line: &[u8]| {
        let mut n = 0usize;
        line.split(|&b| b == b',')
            .skip(1)
            .all(|f| {
                n += 1;
                number(f.trim_ascii()).is_some()
            })
            .then_some(n)
    };
    if dimension_label(first_field(first)).is_some() {
        return numbers(first) == Some(6);
    }
    let Some(second) = lines.next() else { return false };
    numbers(first) == Some(7) && hits_label(first_field(second)) == Some(first_field(first))
}

fn reals<const N: usize>(fields: &[&[u8]], at: Position) -> Result<Option<[f64; N]>, IoError> {
    if fields.len() != N {
        return Ok(None);
    }
    let mut out = [0.0; N];
    for (slot, f) in out.iter_mut().zip(fields) {
        *slot = number_at(f, at, "pcdmis_bad_real")?;
    }
    Ok(Some(out))
}

/// Parses a PC-DMIS "Generic" text export into a [`TranscribedTable`].
pub fn parse_generic_export(
    bytes: &[u8],
    options: &DecodeOptions,
    budget: &mut Budget,
) -> Result<TranscribedTable, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let unit = FileUnit::resolve(None, options.length_unit)?;
    let mut table = TranscribedTable::new(DimFormat::PcDmisGeneric);
    for (name, text) in [
        ("minus_tolerance", "read as below nominal, the default of the setting Minus Tols Show Negative"),
        ("signs", "as exported; the setting Positive Reporting can have turned them and leaves no trace"),
    ] {
        table.metadata.insert(name.to_string(), UntrustedText::new(text));
    }
    // The feature line that hits may still follow.
    let mut last: &[u8] = b"";
    for line in Lines::new(bytes) {
        let at = line.at;
        budget.charge_elements(1, at)?;
        if line.bytes.trim_ascii().is_empty() {
            continue;
        }
        let mut fields: Vec<&[u8]> = Vec::new();
        for f in line.bytes.split(|&b| b == b',').skip(1) {
            push(&mut fields, f.trim_ascii(), budget, at)?;
        }
        let head = first_field(line.bytes);
        if let Some((label, axis)) = dimension_label(head) {
            let Some(v) = reals::<6>(&fields, at)? else {
                return Err(malformed(at, "pcdmis_bad_dimension_line"));
            };
            let [_, _, written_minus, ..] = v;
            if written_minus < 0.0 {
                return Err(malformed(at, "pcdmis_sign_of_minus_tolerance_unclear"));
            }
            let is_length = matches!(axis, b"X" | b"Y" | b"Z" | b"D" | b"R" | b"L" | b"H");
            let mut out = [0.0; 6];
            for (slot, v) in out.iter_mut().zip(v) {
                *slot = if is_length { unit.metres(v, at)? } else { v };
            }
            let [nominal, plus, minus, measured, deviation, out_of_tol] = out;
            let mut lexical_values = BTreeMap::new();
            for (key, raw) in
                ["nominal", "upper_tol", "lower_tol", "actual", "deviation", "out_of_tol"].iter().zip(fields.iter())
            {
                insert_lexical(&mut lexical_values, key, raw, budget, at)?;
            }
            let row = TranscribedCharacteristic {
                id: untrusted(label, budget, at)?,
                kind: untrusted(axis, budget, at)?,
                feature: None,
                quantity: if is_length { Quantity::Length } else { Quantity::Unknown },
                actual: Some(measured),
                reported: None,
                nominal: Some(nominal),
                upper_tol: Some(plus),
                lower_tol: Some(0.0 - minus),
                deviation: Some(deviation),
                out_of_tol: Some(out_of_tol),
                verdict: None,
                extra: Vec::new(),
                unit_hint: None,
                lexical_values,
            };
            push(&mut table.characteristics, row, budget, at)?;
        } else if let Some(label) = hits_label(head) {
            let Some([x, y, z, i, j, k]) = reals::<6>(&fields, at)? else {
                return Err(malformed(at, "pcdmis_bad_hits_line"));
            };
            let feature = table.features.last_mut().filter(|_| last == label);
            let feature = feature.ok_or(malformed(at, "pcdmis_hits_without_feature"))?;
            push(&mut feature.hits, (unit.metres3([x, y, z], at)?, [i, j, k]), budget, at)?;
        } else if let Some([x, y, z, i, j, k, d]) = reals::<7>(&fields, at)?.filter(|_| !head.is_empty()) {
            let mut lexical_values = BTreeMap::new();
            for (key, raw) in ["x", "y", "z", "i", "j", "k", "diameter"].iter().zip(fields.iter()) {
                insert_lexical(&mut lexical_values, key, raw, budget, at)?;
            }
            let feature = TranscribedFeature {
                label: untrusted(head, budget, at)?,
                kind: untrusted(b"", budget, at)?,
                role: FeatureRole::Actual,
                position_m: unit.metres3([x, y, z], at)?,
                direction: Some([i, j, k]),
                normal: None,
                diameter_m: Some(unit.metres(d, at)?),
                hits: Vec::new(),
                lexical_values,
            };
            push(&mut table.features, feature, budget, at)?;
            last = head;
        } else {
            tally(&mut table.skipped, b"unread_line", budget, at)?;
        }
    }
    if table.characteristics.is_empty() && table.features.is_empty() {
        return Err(malformed(end_of(bytes), "pcdmis_no_readable_line"));
    }
    Ok(table)
}
