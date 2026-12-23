//! E57 scans: `import.cloud_e57@1` (`IO.CLOUD.E57.READ`) and `export.cloud_e57@1` (`IO.CLOUD.E57.WRITE`).
//!
//! Each scan becomes one element with the points as the scanner wrote them. The place of the scanner
//! is the pose of the element, never applied to what is stored. E57 lengths are metres
//! \[unverified\], so the import takes no unit.

mod write;

pub use write::{export_command, E57Out, ScanExport};

use crate::doc::{self, CloudMeta, Entity, Pose, WORLD};
use crate::spool::Spool;
use crate::stream::{record_bytes, AttributeId, PointBatch, PointSink, ScanKey, SinkConfig};
use fid_canon::CValue;
use fid_geo_ooc::{ChannelSet, PointAttrs};
use fid_io_e57::cvec::{CvecError, CvecOptions, CvecReader, FieldColumn, FieldPrecision, RecordBatch};
use fid_io_e57::xml::{read_section, FieldKind, Scalar, ScalarRange, ScanDesc, XmlSectionError};
use fid_io_e57::{LogicalReader, PhysError};
use fid_io_reg::detect::{Matcher, Origin, Phase, Signature, VersionRange};
use fid_io_reg::env::import::{ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::LengthUnit;
use fid_io_reg::prov::{ReaderId, ReaderInfo, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, TypeName};
use fid_io_reg::{
    Budget, DetectError, Direction, FormatDescriptor, IoError, LimitRequest, Position, Principal, Registry,
    UntrustedText,
};
use fid_num::f;
use std::collections::BTreeMap;

pub const FORMAT: &str = "cloud-e57";
/// Largest difference of a quaternion's norm from one that is only reported.
const POSE_REFUSED: f64 = 1e-3;
const POSE_WARNED: f64 = 1e-6;
const FROM_FILE: [AttributeId; 3] = [AttributeId::Intensity, AttributeId::Colour, AttributeId::Timestamp];

/// Registers the import and the export format.
pub fn register(reg: &mut Registry) -> Result<(), DetectError> {
    let invalid = |field| move |_| DetectError::Invalid { field, reason: "E57" };
    let text = |s: &str| CValue::Str(s.to_string());
    let obj = |fields: Vec<(&str, CValue)>| CValue::Obj(fields.into_iter().map(|(k, v)| (k.into(), v)).collect());
    let list = |items: CValue, about: &str| {
        obj(vec![
            ("type", text("array")),
            ("items", items),
            ("minItems", CValue::Num(1.0)),
            ("description", text(about)),
        ])
    };
    let names = CValue::Arr(FROM_FILE.iter().map(|a| text(a.as_str())).collect());
    let options = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        (
            "properties",
            obj(vec![
                (
                    "scans",
                    list(
                        obj(vec![("type", text("string"))]),
                        "The scans to import, by number from 0 or by guid; all by default.",
                    ),
                ),
                (
                    "attributes",
                    list(
                        obj(vec![("type", text("string")), ("enum", names)]),
                        "The attributes to import; all that the scan has by default.",
                    ),
                ),
            ]),
        ),
    ]);
    reg.register(FormatDescriptor::new(
        FormatId::new(FORMAT).map_err(invalid("format"))?,
        VersionRange::new("1", "*")?,
        vec![Signature::new(0, Matcher::Bytes(fid_io_e57::SIGNATURE.to_vec()), 90)?],
        vec!["e57".into()],
        options,
        Phase::new(1).ok_or(DetectError::Invalid { field: "phase", reason: "E57" })?,
        Origin::FirstParty,
        Direction::Import,
    )?)?;
    let attributes = list(
        obj(vec![("type", text("string"))]),
        "The attributes to write, intensity or colour; both by default. Another is refused by its name.",
    );
    let options = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj(vec![("attributes", attributes)])),
    ]);
    reg.register(FormatDescriptor::new(
        FormatId::new(FORMAT).map_err(invalid("format"))?,
        VersionRange::new("1", "*")?,
        Vec::new(),
        vec!["e57".into()],
        options,
        Phase::new(1).ok_or(DetectError::Invalid { field: "phase", reason: "E57" })?,
        Origin::FirstParty,
        Direction::Export,
    )?)
}

/// `import.cloud_e57@1`.
pub fn import_command() -> Result<ImportCommand<E57Reader>, ImportError> {
    ImportCommand::new(E57Reader::new()?, &[])
}

#[derive(Debug, Clone)]
pub struct E57Reader {
    format: FormatId,
    info: ReaderInfo,
}
impl E57Reader {
    pub fn new() -> Result<E57Reader, ImportError> {
        let bad = |_| ImportError::Internal("E57 reader");
        Ok(E57Reader {
            format: FormatId::new(FORMAT).map_err(|_| ImportError::Internal("E57 format"))?,
            info: ReaderInfo {
                id: ReaderId::new("fid-io-cloud-e57").map_err(bad)?,
                version: VersionToken::new("1.0.0").map_err(bad)?,
            },
        })
    }
}

#[derive(Default)]
struct Given {
    scans: Option<Vec<String>>,
    attributes: Option<Vec<AttributeId>>,
}
impl Given {
    fn read(v: &CValue) -> Result<Given, &'static str> {
        let CValue::Obj(o) = v else { return Err("options must be an object") };
        let mut given = Given::default();
        for (key, value) in o {
            let CValue::Arr(items) = value else { return Err("scans and attributes are lists") };
            let words =
                items.iter().map(|v| if let CValue::Str(s) = v { Ok(s.clone()) } else { Err("a list of texts") });
            let words = words.collect::<Result<Vec<_>, _>>()?;
            match key.as_str() {
                "scans" if !words.is_empty() => given.scans = Some(words),
                "attributes" => {
                    let known = |s: &String| AttributeId::from_wire(s).filter(|a| FROM_FILE.contains(a));
                    let list = words.iter().map(known).collect::<Option<Vec<_>>>();
                    given.attributes = Some(list.ok_or("attributes: intensity, colour or timestamp")?);
                }
                _ => return Err("unknown option of an E57 import"),
            }
        }
        Ok(given)
    }

    fn picks(&self, index: usize, scan: &ScanDesc) -> bool {
        let is = |s: &String| s == scan.guid.raw() || s.parse() == Ok(index);
        self.scans.as_ref().is_none_or(|list| list.iter().any(is))
    }
}

fn phys(sink: &mut StageSink<'_, '_>, e: PhysError, details: Vec<String>) -> IoError {
    match e {
        PhysError::LimitExceeded { limit, value, at } => {
            IoError::LimitExceeded { limit, value, at: Position::byte(at) }
        }
        PhysError::Io { kind, at } => IoError::Io { kind, at: Position::byte(at) },
        PhysError::ChecksumMismatch { offset } => {
            sink.reject("checksum_mismatch", Some(Position::byte(offset)), details)
        }
        PhysError::TruncatedFile { at } => sink.reject("truncated_file", Some(Position::byte(at)), details),
        PhysError::Malformed { field } => {
            let about = std::iter::once(format!("header field {}", field.as_str())).chain(details);
            sink.reject("malformed", None, about)
        }
    }
}

fn section(sink: &mut StageSink<'_, '_>, e: XmlSectionError) -> IoError {
    match e {
        XmlSectionError::Phys(e) => phys(sink, e, vec!["the XML section".into()]),
        XmlSectionError::Io { kind, at } => IoError::Io { kind, at },
        XmlSectionError::Malformed { reason, at } => sink.reject("malformed", Some(at), [format!("reason: {reason}")]),
        XmlSectionError::TruncatedFile { at } => sink.reject("truncated_file", Some(at), ["the XML section".into()]),
        XmlSectionError::LimitExceeded { bound, value, at } => {
            sink.reject("limit_exceeded", Some(at), [format!("{bound:?}: {value}")])
        }
        XmlSectionError::Content { reason, scan } => {
            let scan = scan.map(|i| format!("scan: {i}"));
            sink.reject("malformed", None, std::iter::once(format!("reason: {reason}")).chain(scan))
        }
    }
}

fn records(sink: &mut StageSink<'_, '_>, e: CvecError, scan: usize) -> IoError {
    let mut details = vec![format!("scan: {scan}")];
    match e {
        CvecError::Phys(e) => phys(sink, e, details),
        CvecError::LimitExceeded { limit, value, .. } => {
            IoError::LimitExceeded { limit, value, at: Position::byte(sink.source().bytes_hashed()) }
        }
        CvecError::Malformed { offset, field, record, reason, .. } => {
            details.push(format!("reason: {reason}"));
            details.extend(field.map(|f| format!("field: {f}")));
            details.extend(record.map(|r| format!("record: {r}")));
            sink.reject("malformed", Some(Position::byte(offset)), details)
        }
        CvecError::InvalidInput { reason, .. } => {
            details.push(format!("reason: {reason}"));
            sink.reject("malformed", None, details)
        }
    }
}

/// The pose with its quaternion brought to length one, and how far it was from it.
fn placed(p: &fid_io_e57::xml::Pose) -> Option<(Pose, f64)> {
    let norm = p.quaternion_norm();
    let off = (norm - 1.0).abs();
    if off.is_nan() || off > POSE_REFUSED {
        return None;
    }
    let [w, x, y, z] = if norm == 1.0 { p.q } else { p.q.map(|v| v / norm) };
    let r = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
    ];
    Some((Pose { r, t: p.t }, off))
}

fn real(column: Option<&FieldColumn>, i: usize) -> Option<f64> {
    match column? {
        FieldColumn::F64(v) => v.get(i).copied(),
        FieldColumn::F32(v) => v.get(i).map(|v| f64::from(*v)),
        FieldColumn::I64(v) => v.get(i).map(|v| *v as f64),
        FieldColumn::Scaled(v) => v.values().get(i).copied(),
    }
}

fn scalar(s: Scalar) -> f64 {
    match s {
        Scalar::Integer(v) => v as f64,
        Scalar::Float(v) => v,
        Scalar::ScaledInteger { raw, scale, offset } => {
            fid_io_e57::cvec::scaled_value(scale.unwrap_or(1.0), offset.unwrap_or(0.0), raw).unwrap_or(f64::NAN)
        }
    }
}

/// Which column of a scan's records holds what.
struct Fields {
    at: BTreeMap<&'static str, usize>,
    spherical: bool,
    channels: ChannelSet,
    colour_limits: [(f64, f64); 3],
}

const CARTESIAN: [&str; 3] = ["cartesianX", "cartesianY", "cartesianZ"];
const SPHERICAL: [&str; 3] = ["sphericalRange", "sphericalAzimuth", "sphericalElevation"];
const COLOUR: [&str; 3] = ["colorRed", "colorGreen", "colorBlue"];
const KNOWN: [&str; 16] = [
    "cartesianX",
    "cartesianY",
    "cartesianZ",
    "sphericalRange",
    "sphericalAzimuth",
    "sphericalElevation",
    "cartesianInvalidState",
    "sphericalInvalidState",
    "intensity",
    "isIntensityInvalid",
    "colorRed",
    "colorGreen",
    "colorBlue",
    "isColorInvalid",
    "timeStamp",
    "isTimeStampInvalid",
];

/// What one record is.
enum Record {
    /// With which attributes the file calls invalid, in the order of [`FROM_FILE`].
    Point([f64; 3], PointAttrs, [bool; 3]),
    Invalid,
}

impl Fields {
    /// The fields of `scan`, and the names of those that are not read.
    fn of(scan: &ScanDesc, given: &Given) -> Result<(Fields, Vec<String>), &'static str> {
        let mut at = BTreeMap::new();
        let mut unread = Vec::new();
        for (i, field) in scan.prototype.iter().enumerate() {
            match KNOWN.iter().find(|k| field.name.is(k)) {
                Some(name) => {
                    at.insert(*name, i);
                }
                None => unread.push(field.name.to_string()),
            }
        }
        let has = |names: &[&str]| names.iter().all(|n| at.contains_key(n));
        let spherical = !has(&CARTESIAN);
        if spherical && !has(&SPHERICAL) {
            return Err("coordinates_missing");
        }
        let wanted = |a| given.attributes.as_ref().is_none_or(|list| list.contains(&a));
        let present = [
            (AttributeId::Intensity, at.contains_key("intensity")),
            (AttributeId::Colour, has(&COLOUR)),
            (AttributeId::Timestamp, at.contains_key("timeStamp")),
        ];
        let channels = present.iter().filter(|(a, p)| *p && wanted(*a));
        let channels = channels.fold(ChannelSet::EMPTY, |s, (a, _)| s.with(a.channel()));
        let declared = |r: &ScalarRange| (scalar(r.minimum), scalar(r.maximum));
        let colour_limits = match &scan.color_limits {
            Some(l) => [declared(&l.red), declared(&l.green), declared(&l.blue)],
            // Without limits of the scan, those of the fields.
            None => COLOUR.map(|name| {
                let kind = at.get(name).and_then(|i| scan.prototype.get(*i)).map(|f| f.kind);
                match kind {
                    Some(FieldKind::Integer { minimum: Some(a), maximum: Some(b) }) => (a as f64, b as f64),
                    Some(FieldKind::Float { minimum: Some(a), maximum: Some(b), .. }) => (a, b),
                    _ => (0.0, 255.0),
                }
            }),
        };
        Ok((Fields { at, spherical, channels, colour_limits }, unread))
    }

    fn record(&self, batch: &RecordBatch, i: usize) -> Result<Record, &'static str> {
        let get = |name: &str| real(self.at.get(name).and_then(|c| batch.fields.get(*c)), i);
        let flag = |name: &str| get(name).is_some_and(|v| v != 0.0);
        let three = |names: [&str; 3]| -> Result<[f64; 3], &'static str> {
            let [a, b, c] = names.map(|n| get(n).ok_or("record_too_short"));
            Ok([a?, b?, c?])
        };
        if flag(if self.spherical { "sphericalInvalidState" } else { "cartesianInvalidState" }) {
            return Ok(Record::Invalid);
        }
        let p = if self.spherical { cartesian(three(SPHERICAL)?)? } else { three(CARTESIAN)? };
        let mut a = PointAttrs::default();
        let has = |id: AttributeId| self.channels.contains(id.channel());
        // Every point of a scan has the same attributes, so an invalid one is zero. The caller counts them.
        let mut zero = [false; 3];
        let unless = |invalid: bool, v: f64| if invalid { 0.0 } else { v };
        if has(AttributeId::Intensity) {
            zero[0] = flag("isIntensityInvalid");
            let v = unless(zero[0], get("intensity").ok_or("record_too_short")?) as f32;
            a.intensity = Some(v).filter(|v| v.is_finite());
            a.intensity.ok_or("intensity_out_of_range")?;
        }
        if has(AttributeId::Colour) {
            let mut colour = [0u8; 3];
            zero[1] = flag("isColorInvalid");
            if !zero[1] {
                for ((c, v), (low, high)) in colour.iter_mut().zip(three(COLOUR)?).zip(self.colour_limits) {
                    let v = if (low, high) == (0.0, 255.0) { v } else { (v - low) / (high - low) * 255.0 };
                    if v.is_nan() {
                        return Err("colour_not_a_number");
                    }
                    // A float outside its limits, or a scan with one colour only.
                    *c = v.round_ties_even().clamp(0.0, 255.0) as u8;
                }
            }
            a.colour = Some(colour);
        }
        if has(AttributeId::Timestamp) {
            zero[2] = flag("isTimeStampInvalid");
            let ns = (unless(zero[2], get("timeStamp").ok_or("record_too_short")?) * 1e9).round_ties_even();
            if ns.is_nan() || ns.abs() >= 9.2e18 {
                return Err("timestamp_out_of_range");
            }
            a.timestamp_ns = Some(ns as i64);
        }
        Ok(Record::Point(p, a, zero))
    }
}

/// Range, azimuth and elevation as x, y and z.
fn cartesian([range, azimuth, elevation]: [f64; 3]) -> Result<[f64; 3], &'static str> {
    let num = |r: Result<f64, fid_num::NumError>| r.map_err(|_| "spherical_coordinate");
    let flat = range * num(f::cos(elevation))?;
    Ok([flat * num(f::cos(azimuth))?, flat * num(f::sin(azimuth))?, range * num(f::sin(elevation))?])
}

/// What a scan without a name is called: the number is the one that selects it.
fn unnamed(file: &str, index: usize) -> String {
    format!("{file} scan {index}").trim_start().to_string()
}

/// Refuses more points than the file can hold, over all scans to import, before one is read. A field with
/// one possible value takes no room in the file, so a file can claim any number of points; a real point
/// has at least one bit.
fn room(scans: &[ScanDesc], given: &Given, sink: &mut StageSink<'_, '_>) -> Result<(), IoError> {
    let file = sink.source().bytes_hashed();
    let most = SinkConfig::default().most_bytes(file);
    let fits = |points: u64, bytes: u64| points / 8 <= file && bytes <= most;
    let (mut points, mut bytes, mut chosen, mut single) = (0u64, 0u64, 0u64, None);
    for (index, scan) in scans.iter().enumerate().filter(|(i, s)| given.picks(*i, s)) {
        // A scan whose fields are wrong is refused with its reason when it is read.
        let channels = Fields::of(scan, given).map_or(ChannelSet::EMPTY, |(f, _)| f.channels);
        let (n, size) = (scan.points.records, scan.points.records.saturating_mul(record_bytes(channels)));
        (points, bytes, chosen) = (points.saturating_add(n), bytes.saturating_add(size), chosen + 1);
        single = single.or(fits(n, size).then_some(index));
    }
    if fits(points, bytes) {
        return Ok(());
    }
    let scans = if chosen == 1 { "1 scan" } else { &format!("{chosen} scans") };
    let claim = format!("{points} points in {scans}, for a file of {file} bytes");
    let mut details = vec!["reason: more_points_than_data".to_string(), claim];
    if let Some(index) = single.filter(|_| chosen > 1) {
        details.push(format!("choose single scans, by number: options.scans = [\"{index}\"]"));
    } else {
        details.push(
            "the file is damaged or was not written to its end: export it again from the scanner software".into(),
        );
    }
    Err(sink.reject("malformed", None, details))
}

fn code(name: &'static str) -> Result<Code, IoError> {
    Code::new(name).map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "report_code" })
}

impl Reader for E57Reader {
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn info(&self) -> &ReaderInfo {
        &self.info
    }
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        Given::read(given)?;
        Ok(given.clone())
    }

    fn read(&self, opts: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
        let start = Position::byte(0);
        let given = Given::read(opts).map_err(|reason| IoError::Malformed { at: start, reason })?;
        sink.declare_unit(LengthUnit::M);
        let spool = Spool::read(sink)?;
        let end = Position::byte(sink.source().bytes_hashed());
        let mut file = LogicalReader::open(spool).map_err(|e| phys(sink, e, Vec::new()))?;
        // The section has its own bounds; its scans are counted against the import below.
        let budget = Budget::new(Principal::Agent, &LimitRequest::default())?;
        let xml = read_section(&mut file, budget).map_err(|e| section(sink, e))?;
        if let Some(n) = xml.images2d().filter(|n| *n > 0) {
            report.warn(&code("images_not_imported")?, None, &UntrustedText::new(&n.to_string()));
        }
        if let Some(missing) = given
            .scans
            .iter()
            .flatten()
            .find(|s| !xml.scans().iter().enumerate().any(|(i, d)| *s == d.guid.raw() || s.parse() == Ok(i)))
        {
            return Err(sink.reject("scan_not_found", None, [missing.clone()]));
        }

        room(xml.scans(), &given, sink)?;
        let mut points = PointSink::new(WORLD, SinkConfig::default());
        let mut found: BTreeMap<ScanKey, Entity> = BTreeMap::new();
        for (index, scan) in xml.scans().iter().enumerate().filter(|(i, s)| given.picks(*i, s)) {
            sink.source().budget_mut().charge_elements(1, end)?;
            let about = |what: String| UntrustedText::new(&format!("scan {index}: {what}"));
            let pose = match &scan.pose {
                None => None,
                Some(p) => {
                    let Some((pose, off)) = placed(p) else {
                        let details = ["reason: pose_not_unit".into(), format!("scan: {index}")];
                        return Err(sink.reject("malformed", None, details));
                    };
                    if off > POSE_WARNED {
                        report.warn(&code("pose_normalised")?, None, &about(format!("{off:e} from length one")));
                    }
                    Some(pose)
                }
            };
            let refuse = |sink: &mut StageSink<'_, '_>, reason: &str, record: Option<u64>| {
                let details = [format!("reason: {reason}"), format!("scan: {index}")];
                sink.reject("malformed", None, details.into_iter().chain(record.map(|r| format!("record: {r}"))))
            };
            let (fields, unread) = Fields::of(scan, &given).map_err(|reason| refuse(sink, reason, None))?;
            if !unread.is_empty() {
                report.warn(&code("fields_not_imported")?, None, &about(unread.join(", ")));
            }
            let mut reader =
                CvecReader::open_scan(&mut file, scan, CvecOptions::default()).map_err(|e| records(sink, e, index))?;
            let precision = {
                let names = if fields.spherical { SPHERICAL } else { CARTESIAN };
                names.map(|n| match fields.at.get(n).and_then(|i| reader.fields().get(*i)).map(|f| f.precision()) {
                    Some(FieldPrecision::F64) => "f64".to_string(),
                    Some(FieldPrecision::F32) => "f32".to_string(),
                    Some(FieldPrecision::Scaled { scale }) => format!("scaled {scale:e}"),
                    Some(FieldPrecision::Integer) => "integer".to_string(),
                    None => "unknown".to_string(),
                })
            };
            let key = points.begin_scan(fields.channels);
            let (mut invalid, mut record, mut zeros) = (0u64, 0u64, [0u64; 3]);
            while let Some(batch) = reader.next_batch().map_err(|e| records(sink, e, index))? {
                let mut out = PointBatch::default();
                for i in 0..batch.len() {
                    match fields.record(&batch, i).map_err(|reason| refuse(sink, reason, Some(record)))? {
                        Record::Invalid => invalid += 1,
                        Record::Point(p, a, zero) => {
                            zeros.iter_mut().zip(zero).for_each(|(n, z)| *n += u64::from(z));
                            out.points.push(p);
                            if fields.channels != ChannelSet::EMPTY {
                                out.attrs.push(a);
                            }
                        }
                    }
                    record += 1;
                }
                points.push(key, &out, sink.source().budget_mut(), end)?;
            }
            if invalid > 0 {
                report.warn(&code("invalid_points_skipped")?, None, &about(invalid.to_string()));
            }
            for (a, n) in FROM_FILE.iter().zip(zeros).filter(|(_, n)| *n > 0) {
                report.warn(&code("invalid_attributes_zero")?, None, &about(format!("{} of {n} points", a.as_str())));
            }
            if points.points(key) == 0 {
                report.warn(&code("scan_without_points")?, None, &about(scan.guid.raw().to_string()));
            }
            let named = scan.name.as_ref().map(|n| n.raw()).filter(|n| !n.is_empty());
            let entity = Entity {
                place: Some(index as u64),
                name: UntrustedText::new(&match named {
                    Some(name) => name.to_string(),
                    // The only scan is called what the file is called.
                    None if xml.scans().len() == 1 => String::new(),
                    None => unnamed(sink.file_label(), index),
                }),
                labels: None,
                meta: CloudMeta {
                    pose,
                    precision: Some(precision),
                    converted_from: fields.spherical.then(|| "spherical".to_string()),
                    ..CloudMeta::default()
                },
            };
            if fields.spherical {
                sink.declare("converted_from", UntrustedText::new("spherical"));
            }
            // The provenance holds a limited number of texts.
            let listed = index < 100;
            if let Some(l) =
                scan.intensity_limits.filter(|_| listed && fields.channels.contains(AttributeId::Intensity.channel()))
            {
                let limits = format!("{} to {}", scalar(l.minimum), scalar(l.maximum));
                sink.declare(&format!("scan_{index}_intensity_limits"), UntrustedText::new(&limits));
            }
            if listed {
                sink.declare(&format!("scan_{index}_guid"), UntrustedText::new(scan.guid.raw()));
            }
            found.insert(key, entity);
        }
        let total: u64 = found.keys().map(|k| points.points(*k)).sum();
        if total == 0 {
            return Err(sink.reject("malformed", None, ["reason: no_points".into()]));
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
