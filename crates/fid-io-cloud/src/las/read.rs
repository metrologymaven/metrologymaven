use super::unit::{declared, wkt_text, Declared, FileUnit};
use crate::doc::{self, AxisRounding, CloudMeta, Entity, WORLD};
use crate::spool::Spool;
use crate::stream::{AttributeId, PointBatch, PointSink, SinkConfig};
use fid_canon::CValue;
use fid_geo_ooc::{ChannelSet, PointAttrs};
use fid_io_las::quant::{Axis, QuantPlan};
use fid_io_las::{LasError, LasReader, RawPointBatch, ReaderOptions, Vlr, VlrKind};
use fid_io_reg::env::import::{ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::LengthUnit;
use fid_io_reg::prov::{ReaderId, ReaderInfo, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, TypeName};
use fid_io_reg::{IoError, Position, UntrustedText};
use std::io::{Read as _, Seek as _, SeekFrom};

/// `import.cloud_las@1`.
pub fn import_command() -> Result<ImportCommand<LasPoints>, ImportError> {
    ImportCommand::new(LasPoints::new()?, &[])
}

/// The reader of LAS files as an import.
#[derive(Debug, Clone)]
pub struct LasPoints {
    format: FormatId,
    info: ReaderInfo,
}
impl LasPoints {
    pub fn new() -> Result<LasPoints, ImportError> {
        let bad = |_| ImportError::Internal("LAS reader");
        Ok(LasPoints {
            format: FormatId::new(super::FORMAT).map_err(|_| ImportError::Internal("LAS format"))?,
            info: ReaderInfo {
                id: ReaderId::new("fid-io-cloud-las").map_err(bad)?,
                version: VersionToken::new("1.0.0").map_err(bad)?,
            },
        })
    }
}

/// The option for the one common unit of LAS files that no unit parameter has.
pub(super) const SURVEY_FOOT: &str = "us_survey_foot";

#[derive(Default)]
struct Chosen {
    attributes: Option<Vec<AttributeId>>,
    survey_foot: bool,
}

fn chosen(v: &CValue) -> Result<Chosen, &'static str> {
    let CValue::Obj(o) = v else { return Err("options must be an object") };
    let mut found = Chosen::default();
    for (key, value) in o {
        match (key.as_str(), value) {
            ("attributes", CValue::Arr(items)) => found.attributes = Some(super::write::attributes(items)?),
            (SURVEY_FOOT, CValue::Bool(yes)) => found.survey_foot = *yes,
            _ => return Err("unknown option of a LAS import"),
        }
    }
    Ok(found)
}

fn refused(sink: &mut StageSink<'_, '_>, e: LasError) -> IoError {
    match e {
        LasError::LimitExceeded { limit, value, at } => IoError::LimitExceeded { limit, value, at: Position::byte(at) },
        LasError::Io { kind, at } => IoError::Io { kind, at: Position::byte(at) },
        e => sink.reject(e.code(), None, [e.to_string()]),
    }
}

fn code(name: &'static str) -> Result<Code, IoError> {
    Code::new(name).map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "report_code" })
}

/// The unit of the coordinates: what the file says, and what the caller says only where the file says
/// nothing that is understood.
fn unit(
    said: Declared,
    survey_foot: bool,
    sink: &mut StageSink<'_, '_>,
    report: &mut ReportBuilder,
) -> Result<FileUnit, IoError> {
    let caller = match (sink.caller_unit(), survey_foot) {
        (Some(unit), true) => {
            let why = format!("{SURVEY_FOOT} and the unit {} cannot both be right", unit.symbol());
            return Err(sink.reject("unit_conflict", None, [why]));
        }
        (None, true) => Some(FileUnit::SurveyFoot),
        (given, false) => given.map(FileUnit::Known),
    };
    let mut refuse = |code, help: String| Err(sink.reject(code, None, [help]));
    // How the caller gives one of the units that the file names.
    let by_name = |units: &[Option<FileUnit>]| {
        let list: Vec<String> = units
            .iter()
            .flatten()
            .map(|u| match u {
                FileUnit::Known(u) => format!("the unit {}", u.symbol()),
                FileUnit::SurveyFoot => format!("the option {SURVEY_FOOT} for the US survey foot"),
            })
            .collect();
        list.join(" or ")
    };
    let declares = matches!(said, Declared::Unit(..));
    let found = match (said, caller) {
        (Declared::Angles, _) => {
            return refuse("coordinates_not_lengths", "the coordinates are longitude and latitude, not lengths".into());
        }
        (Declared::Mixed(text), _) => {
            let help = "the file has more than one length unit, and an import has one. Convert it to one unit first";
            return refuse("units_mixed", format!("{help}: {text}"));
        }
        (Declared::Contradictory(text, units), None) => {
            let choice = by_name(&units);
            let choice = if choice.is_empty() { "the unit".into() } else { choice };
            return refuse("unit_required", format!("give {choice}. The file contradicts itself: {text}"));
        }
        (Declared::Contradictory(text, units), Some(given)) => {
            // One of the two is right, not a third. A unit that is not known here cannot be given.
            if units.iter().any(Option::is_some) && !units.contains(&Some(given)) {
                let choice = by_name(&units);
                return refuse("unit_conflict", format!("only {choice} can be given. The file says {text}"));
            }
            report.warn(&code("units_contradict")?, None, &UntrustedText::new(&text));
            given
        }
        (Declared::Unsupported(text), _) => {
            return refuse("unit_unsupported", format!("convert the file to a common unit first: it is in {text}"));
        }
        (Declared::Unit(unit, _), Some(given)) if unit != given => {
            let help = "leave the unit out: the file is in";
            return refuse("unit_conflict", format!("{help} {}, not in {}", unit.name(), given.name()));
        }
        (Declared::Unit(unit, doubt), _) => {
            if let Some(text) = doubt {
                report.warn(&code("vertical_unit_assumed")?, None, &UntrustedText::new(&text));
            }
            unit
        }
        (Declared::Unread(text), None) => {
            return refuse(
                "unit_required",
                format!("give the unit. The file says something that is not understood: {text}"),
            );
        }
        (Declared::Unread(text), Some(given)) => {
            report.warn(&code("declared_unit_not_understood")?, None, &UntrustedText::new(&text));
            given
        }
        (Declared::Nothing, Some(given)) => given,
        (Declared::Nothing, None) => return Err(IoError::UnitRequired),
    };
    match found {
        // The caller's own word is in the record as such.
        FileUnit::Known(unit) if sink.caller_unit() == Some(unit) && !declares => {}
        FileUnit::Known(unit) => sink.declare_unit(unit),
        // The units of the project have no survey foot. The points are stored in metres.
        FileUnit::SurveyFoot => {
            sink.declare_unit(LengthUnit::M);
            sink.declare("length_unit", UntrustedText::new("US survey foot of 1200/3937 m, converted to metres"));
        }
    }
    Ok(found)
}

/// Bit 7 or 6 of the point format marks compressed records.
const FORMAT_AT: usize = 104;

impl Reader for LasPoints {
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn info(&self) -> &ReaderInfo {
        &self.info
    }
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        chosen(given)?;
        Ok(given.clone())
    }

    fn read(&self, opts: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
        let start = Position::byte(0);
        let wanted = chosen(opts).map_err(|reason| IoError::Malformed { at: start, reason })?;
        let mut spool = Spool::read(sink)?;
        let end = Position::byte(sink.source().bytes_hashed());
        let io = |e: std::io::Error| IoError::Io { kind: e.kind(), at: start };
        let mut head = [0u8; FORMAT_AT + 1];
        if spool.read_exact(&mut head).is_ok() && head.starts_with(&fid_io_las::SIGNATURE) && head[FORMAT_AT] >= 64 {
            let help = "a compressed LAZ or COPC file: convert it to LAS first";
            return Err(sink.reject("container_unsupported", None, [help.into()]));
        }
        spool.seek(SeekFrom::Start(0)).map_err(io)?;
        let limits = ReaderOptions { limits: *sink.source().budget_mut().limits(), ..ReaderOptions::default() };
        let mut file = LasReader::open_with(spool, limits).map_err(|e| refused(sink, e))?;

        let header = file.header().clone();
        let format = file.format();
        let known: Vec<&Vlr> = file.vlrs().iter().chain(file.evlrs()).collect();
        for v in known.iter().filter(|v| v.kind() == VlrKind::WktCrs).take(1) {
            if let Some(text) = v.payload.bytes() {
                sink.declare("coordinate_system", UntrustedText::new(&wkt_text(text.as_bytes())));
            }
        }
        let unit = unit(declared(&known), wanted.survey_foot, sink, report)?;
        let factor = |v: f64| unit.metres(v);
        for (key, text) in [
            ("version", format!("{}.{}", header.version_major, header.version_minor)),
            ("point_format", format.id().to_string()),
        ] {
            sink.declare(key, UntrustedText::new(&text));
        }
        sink.declare("generating_software", header.generating_software_text());

        let plan = QuantPlan::from_header(&header).map_err(|e| sink.reject(e.code(), None, [e.to_string()]))?;
        let has = |id: AttributeId| match id {
            AttributeId::Intensity | AttributeId::ScannerId => true,
            AttributeId::Colour => format.rgb_at().is_some(),
            AttributeId::Timestamp => format.gps_at().is_some(),
            _ => false,
        };
        let picked = |id: &AttributeId| has(*id) && wanted.attributes.as_ref().is_none_or(|w| w.contains(id));
        if let Some(missing) = wanted.attributes.iter().flatten().find(|id| !has(**id)) {
            return Err(sink.reject("attribute_missing", None, [missing.as_str().into()]));
        }
        let channels = AttributeId::ALL.into_iter().filter(picked).fold(ChannelSet::EMPTY, |s, a| s.with(a.channel()));
        let mut points = PointSink::new(WORLD, SinkConfig::default());
        let scan = points.begin_scan(channels);
        let (mut brightest, mut classified, mut withheld) = (0u16, false, 0u64);
        while let Some(batch) = file.next_batch().map_err(|e| refused(sink, e))? {
            let made = points_of(&batch, &plan, channels, &factor)
                .map_err(|reason| sink.reject("malformed", None, [format!("reason: {reason}")]))?;
            brightest = batch.attrs.rgb.iter().flatten().flatten().copied().fold(brightest, u16::max);
            classified |= batch.attrs.classification.iter().any(|c| *c > 1);
            withheld += batch.attrs.class_flags.iter().filter(|f| **f & WITHHELD != 0).count() as u64;
            points.push(scan, &made, sink.source().budget_mut(), end)?;
        }
        let total = points.points(scan);
        if withheld > 0 {
            report.warn(&code("withheld_points_skipped")?, None, &UntrustedText::new(&withheld.to_string()));
        }
        if total == 0 {
            return Err(sink.reject("malformed", None, ["reason: no_points".into()]));
        }
        if (1..256).contains(&brightest) && channels.contains(AttributeId::Colour.channel()) {
            // LAS colours have 16 bits. This file seems to hold 8, which import as black.
            report.warn(&code("colours_nearly_black")?, None, &UntrustedText::new(&brightest.to_string()));
        }
        let extra = file.extra_layout().len();
        let mut unread: Vec<String> = Vec::new();
        if classified {
            unread.push("classification".into());
        }
        if extra > 0 {
            unread.push(format!("{extra} extra attributes"));
        }
        if file.waveform().points_with_packets > 0 {
            unread.push("waveforms".into());
        }
        if !unread.is_empty() {
            report.warn(&code("fields_not_imported")?, None, &UntrustedText::new(&unread.join(", ")));
        }
        let rounding = plan.axes().map(|a| AxisRounding {
            scale: factor(a.scale()),
            offset: factor(a.offset()),
            u: factor(a.u_quant()),
        });
        for (name, a) in ["rounding_x", "rounding_y", "rounding_z"].into_iter().zip(&rounding) {
            let text = format!("scale {:e} m, offset {} m, u {:e} m", a.scale, a.offset, a.u);
            report.metadata(code(name)?, &UntrustedText::new(&text));
        }
        let meta = CloudMeta {
            rounding: Some(rounding),
            precision: Some(rounding.map(|a| format!("scaled {:e}", a.scale))),
            ..CloudMeta::default()
        };
        doc::stage(points, sink, report, |_| Entity {
            place: None,
            name: UntrustedText::new(""),
            labels: None,
            meta: meta.clone(),
        })?;
        if let Ok(kind) = TypeName::new("cloud.point") {
            report.count(&kind, total);
        }
        Ok(())
    }
}

/// The class flag of a point that is not to be used, in every point format.
const WITHHELD: u8 = 0b100;

fn points_of(
    raw: &RawPointBatch,
    plan: &QuantPlan,
    channels: ChannelSet,
    metres: &impl Fn(f64) -> f64,
) -> Result<PointBatch, &'static str> {
    let has = |id: AttributeId| channels.contains(id.channel());
    let mut out = PointBatch::default();
    for (i, ((x, y), z)) in raw.xi.iter().zip(&raw.yi).zip(&raw.zi).enumerate() {
        if raw.attrs.class_flags.get(i).is_some_and(|f| f & WITHHELD != 0) {
            continue;
        }
        let at = |axis, v: &i32| metres(plan.decode(axis, *v));
        out.points.push([at(Axis::X, x), at(Axis::Y, y), at(Axis::Z, z)]);
        if channels == ChannelSet::EMPTY {
            continue;
        }
        let mut a = PointAttrs::default();
        let short = "record_too_short";
        if has(AttributeId::Intensity) {
            a.intensity = Some(f32::from(*raw.attrs.intensity.get(i).ok_or(short)?));
        }
        if has(AttributeId::ScannerId) {
            a.scanner_id = Some(u32::from(*raw.attrs.point_source_id.get(i).ok_or(short)?));
        }
        if has(AttributeId::Colour) {
            let rgb = raw.attrs.rgb.as_ref().and_then(|c| c.get(i)).ok_or(short)?;
            // 65535 is 255 times 257.
            a.colour = Some(rgb.map(|v| ((u32::from(v) + 128) / 257) as u8));
        }
        if has(AttributeId::Timestamp) {
            let seconds = raw.attrs.gps_time.as_ref().and_then(|c| c.get(i)).ok_or(short)?;
            let ns = (seconds * 1e9).round_ties_even();
            if ns.is_nan() || ns.abs() >= 9.2e18 {
                return Err("timestamp_out_of_range");
            }
            a.timestamp_ns = Some(ns as i64);
        }
        out.attrs.push(a);
    }
    Ok(out)
}
