//! Part 21 scratch round trip. Compare 3D model coordinates in metres and
//! preserve the full exchange structure, including entities outside GEO.
use super::{field, reserve, Budget, NormalisedDoc, Position, Result};
use fid_io_step::{
    geom::{map_points, SkipReason},
    parse_with, print, print_with, resolve_header, P21File, PrintOptions, RealStyle, StepHeaderInfo,
};
use std::collections::BTreeMap;

pub struct Step {
    file: P21File,
    header: StepHeaderInfo,
    points: BTreeMap<u64, [f64; 3]>,
}

pub fn read(bytes: &[u8], b: &mut Budget) -> Result<Step> {
    let file = parse_with(bytes, b, &Default::default()).map_err(|e| e.code())?;
    if !file.report.dangling.is_empty() {
        return Err("dangling_reference");
    }
    // Reserve for the representation walk, unit/point maps and the printer's
    // scratch buffers in addition to the parser's own allocation charges.
    let at = Position::byte(bytes.len() as u64);
    let maps = file.report.instances.saturating_mul(256);
    let scratch = (bytes.len() as u64).saturating_mul(8);
    b.charge_alloc(maps.saturating_add(scratch), at).map_err(|e| e.code())?;
    let header = resolve_header(&file, &Default::default()).map_err(|e| e.code())?;
    let mapped = map_points(&file, &header);
    if let Some(skip) = mapped.skipped.first() {
        // Never declare a perfect score by silently omitting a bad point.
        return Err(match skip.reason {
            SkipReason::NoContext => "unit_required",
            SkipReason::ContextConflict => "unit_conflict",
            reason => reason.code(),
        });
    }
    b.check_wall(at).map_err(|e| e.code())?;
    Ok(Step { file, header, points: mapped.points })
}

impl Step {
    pub fn normalise(&self, out: &mut NormalisedDoc, b: &mut Budget) -> Result<()> {
        reserve(b, self.points.len() as u64)?;
        out.coordinates.extend(self.points.values().copied());
        for instance in self.file.data.values() {
            // A complex entity contributes to each of its declared types.
            for name in instance.names() {
                *out.counts.entry(name.as_str().to_ascii_lowercase()).or_default() += 1;
            }
        }
        field(out, "schema", &self.header.schema)?;
        field(out, "units", &self.header.unit_groups())?;
        field(out, "file_name", &self.header.file_name)?;
        field(out, "file_description", &self.header.description)?;
        field(out, "originating_system", &self.header.originating_system)?;
        // The canonical form retains entity numbers, references, parameter
        // order and exact real values, ignoring offsets and numeric spelling.
        let canonical = print_with(&self.file, &PrintOptions { reals: RealStyle::Shortest }).map_err(|e| e.code())?;
        out.metadata.insert("step_digest".into(), fid_canon::digest_bytes(canonical.as_bytes()).to_string());
        b.check_wall(Position::byte(b.bytes_used())).map_err(|e| e.code())
    }

    pub fn write(&self, max: u64) -> Result<Vec<u8>> {
        let bytes = print(&self.file).map_err(|e| e.code())?.into_bytes();
        if bytes.len() as u64 > max {
            return Err("limit_exceeded");
        }
        Ok(bytes)
    }
}
