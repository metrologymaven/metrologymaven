use super::table::{Delimiter, Field};
use crate::stream::{AttributeId, AttributeSelection, AttributeType, CloudSource, Column, FormatCapabilities};
use fid_canon::CValue;
use fid_geo_ooc::ChannelSet;
use fid_geo_types::PointCloud;
use fid_io_reg::env::export::{ByteSink, ExportCommand, ExportError, Writer};
use fid_io_reg::prov::LengthUnit;
use fid_io_reg::prov::VersionToken;
use fid_io_reg::report::{Code, FormatId, ReportBuilder, ReportText};
use fid_io_reg::{IoError, Position, UntrustedText};
use std::fmt::Write as _;

/// Most decimal places.
pub const MAX_DIGITS: u8 = 17;

/// A point cloud to export, with the names of its points if it has any.
#[derive(Debug, Clone)]
pub struct CloudExport {
    pub cloud: PointCloud,
    pub labels: Option<Vec<String>>,
}

const HELD: FormatCapabilities = FormatCapabilities {
    supported: &[
        (AttributeId::Normal, AttributeType::F64x3),
        (AttributeId::Intensity, AttributeType::F32),
        (AttributeId::Colour, AttributeType::U8x3),
        (AttributeId::ScannerId, AttributeType::U32),
        (AttributeId::Timestamp, AttributeType::I64),
        (AttributeId::Quality, AttributeType::U16),
    ],
};

/// `export.cloud_ascii@1`.
pub fn export_command() -> Result<ExportCommand<AsciiWriter>, ExportError> {
    ExportCommand::new(AsciiWriter::new()?, &[])
}

#[derive(Debug, Clone)]
pub struct AsciiWriter {
    format: FormatId,
    version: VersionToken,
}
impl AsciiWriter {
    pub fn new() -> Result<AsciiWriter, ExportError> {
        Ok(AsciiWriter {
            format: FormatId::new(super::FORMAT).map_err(|_| ExportError::Internal("point table format"))?,
            version: VersionToken::new("1.0.0").map_err(|_| ExportError::Internal("point table version"))?,
        })
    }
}

struct Given {
    columns: Option<Vec<Field>>,
    delimiter: Delimiter,
    header: bool,
    digits: Option<u8>,
    unit: LengthUnit,
}
impl Given {
    fn read(v: &CValue) -> Result<Given, &'static str> {
        let CValue::Obj(o) = v else { return Err("options must be an object") };
        let mut g =
            Given { columns: None, delimiter: Delimiter::Comma, header: true, digits: None, unit: LengthUnit::M };
        for (key, value) in o {
            match (key.as_str(), value) {
                ("columns", CValue::Str(s)) => {
                    let list = s.split(',').map(|f| Field::from_wire(f.trim())).collect::<Option<Vec<_>>>();
                    let list = list.ok_or("columns: names such as x,y,z,intensity")?;
                    if list.iter().enumerate().any(|(i, f)| list.iter().take(i).any(|g| g == f)) {
                        return Err("columns: a column is named twice");
                    }
                    g.columns = Some(list);
                }
                ("delimiter", CValue::Str(s)) => {
                    g.delimiter = Delimiter::from_wire(s).ok_or("delimiter: comma, semicolon, tab or space")?;
                }
                ("header", CValue::Bool(b)) => g.header = *b,
                ("digits", CValue::Num(n)) if n.fract() == 0.0 && (0.0..=f64::from(MAX_DIGITS)).contains(n) => {
                    g.digits = Some(*n as u8);
                }
                ("unit", CValue::Str(s)) => {
                    g.unit = LengthUnit::ALL.into_iter().find(|u| u.symbol() == s).ok_or("unit: not a length unit")?;
                }
                _ => return Err("unknown option of a point table"),
            }
        }
        Ok(g)
    }
}

fn attribute(f: Field) -> Option<AttributeId> {
    match f {
        Field::X | Field::Y | Field::Z | Field::Label => None,
        Field::Nx | Field::Ny | Field::Nz => Some(AttributeId::Normal),
        Field::R | Field::G | Field::B => Some(AttributeId::Colour),
        Field::Intensity => Some(AttributeId::Intensity),
        Field::ScannerId => Some(AttributeId::ScannerId),
        Field::Timestamp => Some(AttributeId::Timestamp),
        Field::Quality => Some(AttributeId::Quality),
    }
}

/// The columns to write, and the attributes they need.
fn plan(src: &CloudExport, given: &Given) -> (Vec<Field>, AttributeSelection) {
    let columns = given.columns.clone().unwrap_or_else(|| {
        let (all, _) = AttributeSelection::all_of(&src.cloud, &HELD);
        let has = |f: &Field| match attribute(*f) {
            Some(a) => all.columns.contains(&a),
            None => *f != Field::Label || src.labels.is_some(),
        };
        Field::ALL.into_iter().filter(has).collect()
    });
    let mut selection = AttributeSelection::default();
    for a in columns.iter().filter_map(|f| attribute(*f)) {
        if !selection.columns.contains(&a) {
            selection.columns.push(a);
        }
    }
    (columns, selection)
}

impl Writer for AsciiWriter {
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
        o.insert("delimiter".into(), super::text(read.delimiter.as_str()));
        o.insert("header".into(), CValue::Bool(read.header));
        // A unit that was not chosen stays out, so that `write` can say so.
        Ok(CValue::Obj(o))
    }

    fn check_source(&self, src: &CloudExport, opts: &CValue) -> Result<(), ExportError> {
        let given = Given::read(opts).map_err(ExportError::BadOptions)?;
        let (columns, selection) = plan(src, &given);
        let refuse = |code, what: &str| ExportError::Diagnostic {
            code,
            record: ReportText::new(&UntrustedText::new(what)),
            target: super::FORMAT,
        };
        selection
            .check(&HELD, ChannelSet::of(src.cloud.attributes()))
            .map_err(|e| refuse(e.code(), e.attribute().as_str()))?;
        match &src.labels {
            None if columns.contains(&Field::Label) => Err(refuse("attribute_missing", "label")),
            Some(l) if l.len() as u64 != src.cloud.len() => Err(ExportError::Internal("one label per point")),
            _ => Ok(()),
        }
    }

    fn write(
        &self,
        src: &CloudExport,
        opts: &CValue,
        sink: &mut dyn ByteSink,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let at = Position::byte(0);
        let given = Given::read(opts).map_err(|reason| IoError::Malformed { at, reason })?;
        if matches!(opts, CValue::Obj(o) if !o.contains_key("unit")) {
            let code = Code::new("unit_assumed").map_err(|_| IoError::Malformed { at, reason: "report_code" })?;
            let what = "m: the table does not hold its unit, and none was chosen";
            report.warn(&code, None, &UntrustedText::new(what));
        }
        let (columns, selection) = plan(src, &given);
        let delimiter = given.delimiter.text();
        let mut out = String::new();
        if given.header {
            for (i, f) in columns.iter().enumerate() {
                if i > 0 {
                    out.push(delimiter);
                }
                out.push_str(f.as_str());
            }
            out.push('\n');
        }
        let (num, den) = given.unit.ratio();
        let (num, den) = (f64::from(num), f64::from(den));
        let mut labels = src.labels.iter().flatten();
        let mut source = CloudSource::memory(&src.cloud, selection);
        while let Some(batch) = source.next_chunk() {
            let batch = batch?;
            for i in 0..batch.xyz[0].len() {
                let label = labels.next();
                for (k, f) in columns.iter().enumerate() {
                    if k > 0 {
                        out.push(delimiter);
                    }
                    if *f == Field::Label {
                        quoted(&mut out, label.map_or("", String::as_str), given.delimiter);
                        continue;
                    }
                    value(&mut out, &batch, *f, i, |v| v * den / num, given.digits)
                        .ok_or(IoError::Malformed { at, reason: "attribute_missing" })?;
                }
                out.push('\n');
            }
            sink.write_bytes(out.as_bytes())?;
            out.clear();
        }
        sink.write_bytes(out.as_bytes())
    }
}

/// A label with a delimiter, a quote or an end of line goes in quotes.
fn quoted(out: &mut String, s: &str, delimiter: Delimiter) {
    let special = |c: char| matches!(c, '"' | '\n' | '\r' | ' ' | '\t' | '#' | '/') || c == delimiter.text();
    if s.is_empty() || s.contains(special) {
        let _ = write!(out, "\"{}\"", s.replace('"', "\"\"").replace(['\n', '\r'], " "));
    } else {
        out.push_str(s);
    }
}

fn value(
    out: &mut String,
    batch: &crate::stream::CloudBatch,
    f: Field,
    i: usize,
    length: impl Fn(f64) -> f64,
    digits: Option<u8>,
) -> Option<()> {
    // `Display` gives the fewest digits that read back to the same number.
    let mut real = |v: f64| match digits {
        Some(n) => write!(out, "{v:.*}", usize::from(n)).ok(),
        None => write!(out, "{v}").ok(),
    };
    let of = |id| batch.columns.iter().find(|(a, _)| *a == id).map(|(_, c)| c);
    match (f, attribute(f)) {
        (Field::X, _) => real(length(*batch.xyz[0].get(i)?)),
        (Field::Y, _) => real(length(*batch.xyz[1].get(i)?)),
        (Field::Z, _) => real(length(*batch.xyz[2].get(i)?)),
        (_, None) => None,
        (_, Some(id)) => match of(id)? {
            Column::Normal([x, y, z]) => match f {
                Field::Nx => real(*x.get(i)?),
                Field::Ny => real(*y.get(i)?),
                _ => real(*z.get(i)?),
            },
            Column::Colour(c) => {
                let [r, g, b] = *c.get(i)?;
                let v = match f {
                    Field::R => r,
                    Field::G => g,
                    _ => b,
                };
                write!(out, "{v}").ok()
            }
            Column::Intensity(c) => write!(out, "{}", c.get(i)?).ok(),
            Column::ScannerId(c) => write!(out, "{}", c.get(i)?).ok(),
            Column::Timestamp(c) => write!(out, "{}", c.get(i)?).ok(),
            Column::Quality(c) => write!(out, "{}", c.get(i)?).ok(),
        },
    }
}
