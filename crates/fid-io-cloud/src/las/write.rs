use super::unit::metre_keys;
use crate::ascii::CloudExport;
use crate::stream::{AttributeId, AttributeSelection, AttributeType, FormatCapabilities};
use fid_canon::CValue;
use fid_geo_ooc::ChannelSet;
use fid_geo_types::PointCloud;
use fid_io_las::quant::{quantise, write_las, ExportError as LasExport, ExportTarget, WriteScale, MAX_WRITE_SCALE};
use fid_io_las::{AttributeColumns, LasHeader, PointFormat, Vlr, USER_LASF_PROJECTION};
use fid_io_reg::env::export::{ByteSink, ExportCommand, ExportError, Writer};
use fid_io_reg::prov::VersionToken;
use fid_io_reg::report::{Code, FormatId, ReportBuilder, ReportText, TypeName};
use fid_io_reg::{IoError, Position, UntrustedText};
use std::io;

/// What a LAS point holds.
pub(super) const HELD: FormatCapabilities = FormatCapabilities {
    supported: &[
        (AttributeId::Intensity, AttributeType::U16),
        (AttributeId::Colour, AttributeType::U8x3),
        (AttributeId::ScannerId, AttributeType::U16),
        (AttributeId::Timestamp, AttributeType::I64),
    ],
};
const GEO_KEY_DIRECTORY: u16 = 34735;
const AT: Position = Position::byte(0);

pub(super) fn attributes(items: &[CValue]) -> Result<Vec<AttributeId>, &'static str> {
    let known = |v: &CValue| match v {
        CValue::Str(s) => AttributeId::from_wire(s).filter(|a| HELD.supported.iter().any(|(b, _)| a == b)),
        _ => None,
    };
    items.iter().map(known).collect::<Option<Vec<_>>>().ok_or("attributes: intensity, colour, scanner_id or timestamp")
}

/// `export.cloud_las@1`.
pub fn export_command() -> Result<ExportCommand<LasOut>, ExportError> {
    ExportCommand::new(LasOut::new()?, &[])
}

/// The writer of LAS files as an export.
#[derive(Debug, Clone)]
pub struct LasOut {
    format: FormatId,
    version: VersionToken,
}
impl LasOut {
    pub fn new() -> Result<LasOut, ExportError> {
        Ok(LasOut {
            format: FormatId::new(super::FORMAT).map_err(|_| ExportError::Internal("LAS format"))?,
            version: VersionToken::new("1.0.0").map_err(|_| ExportError::Internal("LAS version"))?,
        })
    }
}

struct Given {
    attributes: Option<Vec<AttributeId>>,
    scale: f64,
}
impl Given {
    fn read(v: &CValue) -> Result<Given, &'static str> {
        let CValue::Obj(o) = v else { return Err("options must be an object") };
        let mut given = Given { attributes: None, scale: MAX_WRITE_SCALE };
        for (key, value) in o {
            match (key.as_str(), value) {
                ("attributes", CValue::Arr(items)) => given.attributes = Some(attributes(items)?),
                ("container", CValue::Str(s)) if s == "las" => {}
                ("container", _) => return Err("container: only las is written"),
                ("scale", CValue::Num(n)) if *n > 0.0 && *n <= MAX_WRITE_SCALE => given.scale = *n,
                ("scale", _) => return Err("scale: at most 1e-7 metres"),
                _ => return Err("unknown option of a LAS export"),
            }
        }
        Ok(given)
    }
}

/// Whether LAS can hold every value of an attribute as it is.
fn fits(cloud: &PointCloud, id: AttributeId) -> bool {
    let a = cloud.attributes();
    match id {
        AttributeId::Intensity => {
            let whole = |v: &f32| v.fract() == 0.0 && (0.0..=65535.0).contains(v);
            a.intensity.iter().flatten().all(whole)
        }
        AttributeId::ScannerId => a.scanner_id.iter().flatten().all(|v| u16::try_from(*v).is_ok()),
        _ => true,
    }
}

/// The attributes to write, and those of the cloud that are left out.
fn plan(cloud: &PointCloud, given: &Given) -> (AttributeSelection, Vec<AttributeId>) {
    match &given.attributes {
        Some(columns) => (AttributeSelection { columns: columns.clone() }, Vec::new()),
        None => {
            let (all, mut lost) = AttributeSelection::all_of(cloud, &HELD);
            let (columns, unfit) = all.columns.into_iter().partition(|a| fits(cloud, *a));
            lost.extend(unfit);
            (AttributeSelection { columns }, lost)
        }
    }
}

fn points(cloud: &PointCloud) -> Vec<[f64; 3]> {
    cloud.x().iter().zip(cloud.y()).zip(cloud.z()).map(|((x, y), z)| [*x, *y, *z]).collect()
}

struct Out<'a>(&'a mut dyn ByteSink);
impl io::Write for Out<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_bytes(buf).map_err(IoError::into_io)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Writer for LasOut {
    type Source = CloudExport;

    fn format(&self) -> &FormatId {
        &self.format
    }
    fn version(&self) -> &VersionToken {
        &self.version
    }
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        let read = Given::read(given)?;
        let CValue::Obj(mut o) = given.clone() else { return Err("options must be an object") };
        o.insert("container".into(), super::text("las"));
        o.insert("scale".into(), CValue::Num(read.scale));
        Ok(CValue::Obj(o))
    }

    fn check_source(&self, src: &CloudExport, opts: &CValue) -> Result<(), ExportError> {
        let given = Given::read(opts).map_err(ExportError::BadOptions)?;
        let refuse = |code, what: &str| ExportError::Diagnostic {
            code,
            record: ReportText::new(&UntrustedText::new(what)),
            target: super::FORMAT,
        };
        let (selection, _) = plan(&src.cloud, &given);
        selection
            .check(&HELD, ChannelSet::of(src.cloud.attributes()))
            .map_err(|e| refuse(e.code(), e.attribute().as_str()))?;
        if let Some(unfit) = selection.columns.iter().find(|a| !fits(&src.cloud, **a)) {
            let why = format!("{}: LAS holds whole numbers from 0 to 65535", unfit.as_str());
            return Err(refuse("attribute_unsupported", &why));
        }
        if u32::try_from(src.cloud.len()).is_err() {
            return Err(refuse("too_many_points", "LAS 1.2 holds 4294967295 points"));
        }
        quantise(&points(&src.cloud), WriteScale::PerAxis([given.scale; 3]))
            .map(|_| ())
            .map_err(|e| refuse(e.code(), &e.to_string()))
    }

    fn write(
        &self,
        src: &CloudExport,
        opts: &CValue,
        sink: &mut dyn ByteSink,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let bad = |reason| IoError::Malformed { at: AT, reason };
        let given = Given::read(opts).map_err(bad)?;
        let (selection, lost) = plan(&src.cloud, &given);
        for a in &lost {
            report.lossy(&TypeName::new(a.as_str()).map_err(|_| bad("attribute_name"))?);
        }
        let has = |id| selection.columns.contains(&id);
        let n = src.cloud.x().len();
        let a = src.cloud.attributes();
        let colour = a.colour.as_ref().filter(|_| has(AttributeId::Colour));
        let time = a.timestamp_ns.as_ref().filter(|_| has(AttributeId::Timestamp));
        let format =
            PointFormat::new(u8::from(time.is_some()) + 2 * u8::from(colour.is_some())).ok_or(bad("point_format"))?;
        let intensity = a.intensity.as_ref().filter(|_| has(AttributeId::Intensity));
        let scanner = a.scanner_id.as_ref().filter(|_| has(AttributeId::ScannerId));
        let count = u32::try_from(n).map_err(|_| bad("too_many_points"))?;
        // The nearest double is within half its step: about 120 ns for the seconds since 1980.
        let seconds = |ns: i64| ns as f64 / 1e9;
        let off = |ns: i64| (i128::from((seconds(ns) * 1e9).round_ties_even() as i64) - i128::from(ns)).unsigned_abs();
        let worst = time.iter().flat_map(|t| t.iter()).map(|ns| off(*ns)).max().unwrap_or(0);
        if worst > 0 {
            let code = Code::new("timestamps_rounded").map_err(|_| bad("report_code"))?;
            report.warn(
                &code,
                None,
                &UntrustedText::new(&format!("by up to {worst} ns: LAS holds seconds as a double")),
            );
        }
        let zeros = || vec![0u8; n];
        let columns = AttributeColumns {
            intensity: intensity.map_or_else(|| vec![0; n], |v| v.iter().map(|v| *v as u16).collect()),
            return_number: vec![1; n],
            number_of_returns: vec![1; n],
            scan_direction: zeros(),
            edge_of_flight_line: zeros(),
            classification: zeros(),
            class_flags: zeros(),
            scan_angle_rank: Some(vec![0; n]),
            user_data: zeros(),
            point_source_id: scanner.map_or_else(|| vec![0; n], |v| v.iter().map(|v| *v as u16).collect()),
            gps_time: time.map(|t| t.iter().map(|ns| seconds(*ns)).collect()),
            rgb: colour.map(|c| c.iter().map(|c| c.map(|v| u16::from(v) * 257)).collect()),
            ..AttributeColumns::default()
        };
        let mut header = LasHeader::new(2, format, 0);
        header.legacy_point_count = count;
        header.legacy_points_by_return[0] = count;
        let program = b"Metrology Maven";
        for (to, from) in header.generating_software.iter_mut().zip(program) {
            *to = *from;
        }
        let failed = |e: LasExport| match e {
            LasExport::Las(fid_io_las::LasError::Io { kind, at }) => IoError::Io { kind, at: Position::byte(at) },
            _ => bad("las_export"),
        };
        let keys = Vlr::new(USER_LASF_PROJECTION, GEO_KEY_DIRECTORY, b"metres", metre_keys())
            .map_err(|_| bad("coordinate_system"))?;
        let target = ExportTarget { header: &header, vlrs: &[keys], vlr_padding: &[], evlrs: &[], attrs: columns };
        let scale = WriteScale::PerAxis([given.scale; 3]);
        let (_, made) = write_las(Out(sink), target, &points(&src.cloud), scale).map_err(failed)?;
        let name = Code::new("rounding").map_err(|_| bad("report_code"))?;
        let [x, y, z] = made.max_read_err;
        let text = format!("step {:e} m, largest error {x:e} {y:e} {z:e} m", given.scale);
        report.metadata(name, &UntrustedText::new(&text));
        Ok(())
    }
}
