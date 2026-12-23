//! PTX scans (`IO.CLOUD.PTX`): `import.cloud_ptx@1`.
//!
//! A PTX file is text: scans one after the other, each with a head of ten lines and one line for each
//! cell of its grid. Each scan becomes one element with the points as the file has them. The transform
//! of the head is the pose of the element, never applied to what is stored.

use crate::ascii::{number, Lines};
use crate::doc::{self, CloudMeta, Entity, Pose, WORLD};
use crate::stream::{PointBatch, PointSink, ScanKey, SinkConfig};
use fid_canon::CValue;
use fid_geo_ooc::{Channel, ChannelSet, PointAttrs};
use fid_io_reg::detect::{Matcher, Origin, Phase, Predicate, Signature, VersionRange};
use fid_io_reg::env::import::{ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::{ReaderId, ReaderInfo, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, TypeName};
use fid_io_reg::{DetectError, Direction, FormatDescriptor, IoError, LimitKind, Position, Registry, UntrustedText};
use std::collections::BTreeMap;

pub const FORMAT: &str = "cloud-ptx";
const BATCH: usize = 4096;
/// Largest difference from a rotation, and between the two descriptions of the scanner.
const EXACT: f64 = 1e-9;
/// The same for a head with few digits (D-129).
const ROUNDED: f64 = 1e-3;

/// Registers the import format.
pub fn register(reg: &mut Registry) -> Result<(), DetectError> {
    let text = |s: &str| CValue::Str(s.to_string());
    let obj = |f: Vec<(&str, CValue)>| CValue::Obj(f.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    let options = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj(Vec::new())),
    ]);
    reg.register(FormatDescriptor::new(
        FormatId::new(FORMAT).map_err(|_| DetectError::Invalid { field: "format", reason: "PTX" })?,
        VersionRange::new("1", "*")?,
        vec![Signature::new(0, Matcher::Predicate(Predicate::PtxHead), 10)?],
        vec!["ptx".into()],
        options,
        Phase::new(1).ok_or(DetectError::Invalid { field: "phase", reason: "PTX" })?,
        Origin::FirstParty,
        Direction::Import,
    )?)
}

/// `import.cloud_ptx@1`.
pub fn import_command() -> Result<ImportCommand<PtxReader>, ImportError> {
    ImportCommand::new(PtxReader::new()?, &[])
}

#[derive(Debug, Clone)]
pub struct PtxReader {
    format: FormatId,
    info: ReaderInfo,
}
impl PtxReader {
    pub fn new() -> Result<PtxReader, ImportError> {
        let bad = |_| ImportError::Internal("PTX reader");
        Ok(PtxReader {
            format: FormatId::new(FORMAT).map_err(|_| ImportError::Internal("PTX format"))?,
            info: ReaderInfo {
                id: ReaderId::new("fid-io-cloud-ptx").map_err(bad)?,
                version: VersionToken::new("1.0.0").map_err(bad)?,
            },
        })
    }
}

/// A number of the head, and how many decimals it was written with.
#[derive(Debug, Clone, Copy)]
struct Written {
    value: f64,
    decimals: i32,
}
fn written(text: &str) -> Option<Written> {
    let value = number::plain(text)?;
    let (digits, power) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let after = digits.split_once('.').map_or(0, |(_, d)| d.len());
    let decimals = i32::try_from(after).ok()?.saturating_sub(power.parse::<i32>().ok()?);
    Some(Written { value, decimals })
}
/// How far numbers written like these can be from what they stand for.
fn rounding(all: &[Written]) -> f64 {
    // The most decimals of any: a writer uses one form, and "0" or "1" is short for it.
    match all.iter().map(|w| w.decimals).max().unwrap_or(0) {
        d if d <= 0 => 0.0,
        d => 0.5 * 10f64.powi(-d.min(300)),
    }
}

/// The head of a scan.
struct Head {
    cells: u64,
    pose: Pose,
    /// How far the transform was from a rotation, when more than [`EXACT`].
    turned: Option<f64>,
    /// Whether the scanner's place and axes say something else than the transform.
    differs: bool,
}

type M3 = [[f64; 3]; 3];

/// The largest difference of `m` times its transpose from the identity.
fn off(m: &M3) -> f64 {
    let mut most = 0f64;
    for (i, a) in m.iter().enumerate() {
        for (j, b) in m.iter().enumerate() {
            let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
            most = most.max((dot - f64::from(u8::from(i == j))).abs());
        }
    }
    most
}
/// The rotation next to `m`, by Newton's steps for the polar decomposition.
fn rotation(mut m: M3) -> M3 {
    for _ in 0..4 {
        let dots: M3 = m.map(|a| m.map(|b| a[0] * b[0] + a[1] * b[1] + a[2] * b[2]));
        m = std::array::from_fn(|i| {
            std::array::from_fn(|k| {
                let [a, b, c] = dots[i];
                1.5 * m[i][k] - 0.5 * (a * m[0][k] + b * m[1][k] + c * m[2][k])
            })
        });
    }
    m
}
fn determinant([a, b, c]: &M3) -> f64 {
    a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])
}

/// The lines of numbers of a head after the size of the grid: the place of the scanner, its three axes,
/// and the four rows of the transform.
const ROWS: [usize; 8] = [3, 3, 3, 3, 4, 4, 4, 4];

fn head(cells: u64, rows: &[Vec<Written>], metres: impl Fn(f64) -> f64) -> Result<Head, &'static str> {
    let row = |i: usize| -> Result<[Written; 3], &'static str> {
        rows.get(i).and_then(|r| r.first_chunk::<3>()).copied().ok_or("head_too_short")
    };
    let values = |r: [Written; 3]| r.map(|w| w.value);
    // The transform is written for points as rows: its rows are the axes, and the last is the place.
    let axes = [row(4)?, row(5)?, row(6)?];
    let place = row(7)?;
    let last: Vec<f64> = rows.iter().skip(4).filter_map(|r| r.get(3)).map(|w| w.value).collect();
    if last != [0.0, 0.0, 0.0, 1.0] {
        return Err("transform_not_rigid");
    }
    let m = axes.map(values);
    let far = off(&m);
    // An error of e in each number changes a product of two rows by less than 4 e.
    let allowed = (4.0 * rounding(&axes.concat())).clamp(EXACT, ROUNDED);
    if far.is_nan() || far > allowed || determinant(&m) <= 0.0 {
        return Err("transform_not_orthonormal");
    }
    let turned = (far > EXACT).then_some(far);
    let axis = if turned.is_some() { rotation(m) } else { m };
    let mut differs = false;
    for (a, b) in [(0, 7), (1, 4), (2, 5), (3, 6)] {
        let (a, b) = (row(a)?, row(b)?);
        let near = EXACT + rounding(&a) + rounding(&b);
        differs |= a.iter().zip(&b).any(|(a, b)| (a.value - b.value).abs() > near);
    }
    let pose = Pose { r: std::array::from_fn(|i| axis.map(|a| a[i])), t: values(place).map(metres) };
    Ok(Head { cells, pose, turned, differs })
}

fn code(name: &'static str) -> Result<Code, IoError> {
    Code::new(name).map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "report_code" })
}

/// The channels of points with so many columns.
fn channels(columns: usize) -> Option<ChannelSet> {
    let (intensity, colour) = (ChannelSet::EMPTY.with(Channel::Intensity), Channel::Colour);
    match columns {
        3 => Some(ChannelSet::EMPTY),
        4 => Some(intensity),
        7 => Some(intensity.with(colour)),
        _ => None,
    }
}

impl Reader for PtxReader {
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn info(&self) -> &ReaderInfo {
        &self.info
    }
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        match given {
            CValue::Obj(o) if o.is_empty() => Ok(given.clone()),
            _ => Err("a PTX import has no options"),
        }
    }

    fn read(&self, _: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
        let unit = sink.caller_unit().ok_or(IoError::UnitRequired)?;
        let lengths = number::Lengths::new(unit);
        let (num, den) = unit.ratio();
        let metres = |v: f64| if num == den { v } else { v * f64::from(num) / f64::from(den) };
        let most = sink.source().budget_mut().limits().elements();
        let mut lines = Lines::new();
        let mut points = PointSink::new(WORLD, SinkConfig::default());
        let mut found: BTreeMap<ScanKey, Entity> = BTreeMap::new();
        let mut end = Position::byte(0);
        // The scans count from 1, as in the messages of the programs that write them.
        for number in 1u64.. {
            let refuse = |sink: &mut StageSink<'_, '_>, code, at, reason: &str| {
                sink.reject(code, Some(at), [format!("scan: {number}"), format!("reason: {reason}")])
            };
            let about = |what: String| UntrustedText::new(&format!("scan {number}: {what}"));
            // The size of the grid, one number on a line.
            let mut size = [0u64; 2];
            let mut ended = false;
            for (i, n) in size.iter_mut().enumerate() {
                let Some((line, at)) = lines.next_filled(sink)? else {
                    if i == 0 {
                        ended = true;
                        break;
                    }
                    return Err(refuse(sink, "truncated_file", end, "head_too_short"));
                };
                (end, *n) = (at, line.trim().parse().unwrap_or(0));
                if *n == 0 {
                    return Err(refuse(sink, "malformed", at, "grid_size"));
                }
            }
            if ended {
                break;
            }
            let cells = size[0].saturating_mul(size[1]);
            if cells > most {
                return Err(IoError::LimitExceeded { limit: LimitKind::Elements, value: most, at: end });
            }
            let mut rows = Vec::new();
            for width in ROWS {
                let Some((line, at)) = lines.next_filled(sink)? else {
                    return Err(refuse(sink, "truncated_file", end, "head_too_short"));
                };
                end = at;
                let row: Option<Vec<Written>> = line.split_whitespace().map(written).collect();
                let Some(row) = row.filter(|r| r.len() == width) else {
                    return Err(refuse(sink, "malformed", at, "head_numbers"));
                };
                rows.push(row);
            }
            let head = head(cells, &rows, metres).map_err(|reason| refuse(sink, "malformed", end, reason))?;
            if let Some(off) = head.turned {
                report.warn(&code("pose_normalised")?, None, &about(format!("{off:e} from a rotation")));
            }
            if head.differs {
                let what = "the place and axes of the scanner differ from the transform, which is used";
                report.warn(&code("scanner_pose_differs")?, None, &about(what.into()));
            }

            let mut scan: Option<(ScanKey, usize)> = None;
            let mut batch = PointBatch::default();
            let mut missing = 0u64;
            for cell in 0..head.cells {
                let next = lines.next_filled(sink)?.map(|(line, at)| (line.split_whitespace().collect::<Vec<_>>(), at));
                // A line with one number is the head of the next scan.
                let Some((fields, at)) = next.filter(|(f, _)| f.len() > 1) else {
                    let what = format!("{cell} of {} points", head.cells);
                    return Err(refuse(sink, "truncated_file", end, &what));
                };
                end = at;
                let (key, columns) = match scan {
                    Some(s) => s,
                    None => {
                        let Some(set) = channels(fields.len()) else {
                            return Err(refuse(sink, "malformed", at, "column_count"));
                        };
                        *scan.insert((points.begin_scan(set), fields.len()))
                    }
                };
                match point(&fields, columns, &lengths).map_err(|reason| refuse(sink, "malformed", at, reason))? {
                    None => missing += 1,
                    Some((p, a)) => {
                        batch.points.push(p);
                        if columns > 3 {
                            batch.attrs.push(a);
                        }
                    }
                }
                if batch.points.len() == BATCH || cell + 1 == head.cells {
                    points.push(key, &batch, sink.source().budget_mut(), at)?;
                    batch.points.clear();
                    batch.attrs.clear();
                }
            }
            if missing > 0 {
                report.warn(&code("missing_returns")?, None, &about(missing.to_string()));
            }
            let Some((key, _)) = scan else { continue };
            if points.points(key) == 0 {
                report.warn(&code("scan_without_points")?, None, &about("no point came back".into()));
            }
            let name = format!("{} scan {number}", sink.file_label());
            let entity = Entity {
                place: Some(number - 1),
                name: UntrustedText::new(name.trim_start()),
                labels: None,
                meta: CloudMeta { pose: Some(head.pose), ..CloudMeta::default() },
            };
            found.insert(key, entity);
        }
        let total: u64 = found.keys().map(|k| points.points(*k)).sum();
        if total == 0 {
            return Err(sink.reject("malformed", None, ["reason: no_points".into()]));
        }
        // The only scan of a file is called after it.
        if let (1, Some(only)) = (found.len(), found.values_mut().next()) {
            only.name = UntrustedText::new(sink.file_label());
        }
        let unnamed =
            Entity { place: None, name: UntrustedText::new("scan"), labels: None, meta: CloudMeta::default() };
        doc::stage(points, sink, report, |key| found.remove(&key).unwrap_or_else(|| unnamed.clone()))?;
        if let Ok(kind) = TypeName::new("cloud.point") {
            report.count(&kind, total);
        }
        Ok(())
    }
}

/// A line of the grid. Nothing came back from a cell with the point 0 0 0.
fn point(
    fields: &[&str],
    columns: usize,
    lengths: &number::Lengths,
) -> Result<Option<([f64; 3], PointAttrs)>, &'static str> {
    if fields.len() != columns {
        return Err("column_count");
    }
    let at = |i: usize| fields.get(i).copied().ok_or("column_count");
    let length = |i| lengths.metres(at(i)?).ok_or("not_a_number");
    let p = [length(0)?, length(1)?, length(2)?];
    if p == [0.0; 3] {
        return Ok(None);
    }
    let mut a = PointAttrs::default();
    if columns > 3 {
        let v = number::plain(at(3)?).ok_or("not_a_number")? as f32;
        a.intensity = Some(Some(v).filter(|v| v.is_finite()).ok_or("intensity_out_of_range")?);
    }
    if columns > 4 {
        let byte = |i| at(i)?.parse::<u8>().map_err(|_| "colour_out_of_range");
        a.colour = Some([byte(4)?, byte(5)?, byte(6)?]);
    }
    Ok(Some((p, a)))
}
