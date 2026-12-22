use super::number::{plain, Lengths};
use super::table::{split, ColumnMap, Delimiter, Field, Lines};
use crate::doc::{self, CloudMeta, Entity, Role, WORLD};
use crate::stream::{PointBatch, PointSink, SinkConfig};
use fid_canon::CValue;
use fid_geo_ooc::{Channel, ChannelSet, PointAttrs};
use fid_io_reg::env::import::{ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::{ReaderId, ReaderInfo, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, ReportPos, TypeName};
use fid_io_reg::{IoError, Position, UntrustedText};
use std::borrow::Cow;
use std::collections::BTreeMap;

const BATCH: usize = 4096;

/// `import.cloud_ascii@1`.
pub fn import_command() -> Result<ImportCommand<AsciiReader>, ImportError> {
    ImportCommand::new(AsciiReader::new()?, &[])
}

#[derive(Debug, Clone)]
pub struct AsciiReader {
    format: FormatId,
    info: ReaderInfo,
}

impl AsciiReader {
    pub fn new() -> Result<AsciiReader, ImportError> {
        let bad = |_| ImportError::Internal("point table reader");
        Ok(AsciiReader {
            format: FormatId::new(super::FORMAT).map_err(|_| ImportError::Internal("point table format"))?,
            info: ReaderInfo {
                id: ReaderId::new("fid-io-cloud-ascii").map_err(bad)?,
                version: VersionToken::new("1.0.0").map_err(bad)?,
            },
        })
    }
}

/// The options as the caller gave them; what is not here is found in the file.
#[derive(Default)]
struct Given {
    role: Option<Role>,
    map: Option<String>,
    confirm: bool,
    delimiter: Option<Delimiter>,
    decimal_comma: bool,
    header: Option<bool>,
    skip_bad_rows: bool,
}

impl Given {
    fn read(v: &CValue) -> Result<Given, &'static str> {
        let CValue::Obj(o) = v else { return Err("options must be an object") };
        let mut given = Given::default();
        for (key, value) in o {
            match (key.as_str(), value) {
                ("role", CValue::Str(s)) => given.role = Some(Role::from_wire(s).ok_or("role: nominal or actual")?),
                ("map", CValue::Str(s)) => given.map = Some(s.clone()),
                ("confirm_mapping", CValue::Bool(b)) => given.confirm = *b,
                ("delimiter", CValue::Str(s)) => {
                    given.delimiter = Some(Delimiter::from_wire(s).ok_or("delimiter: comma, semicolon, tab or space")?);
                }
                ("decimal", CValue::Str(s)) if s == "." || s == "," => given.decimal_comma = s == ",",
                ("header", CValue::Bool(b)) => given.header = Some(*b),
                ("skip_bad_rows", CValue::Bool(b)) => given.skip_bad_rows = *b,
                _ => return Err("unknown option of a point table"),
            }
        }
        if given.decimal_comma && given.delimiter == Some(Delimiter::Comma) {
            return Err("a decimal comma needs another delimiter");
        }
        Ok(given)
    }
}

/// Reads one row at a time.
struct Row {
    lengths: Lengths,
    decimal_comma: bool,
    columns: BTreeMap<Field, usize>,
    channels: ChannelSet,
}

impl Row {
    fn point(&self, fields: &[Cow<'_, str>]) -> Result<([f64; 3], PointAttrs), &'static str> {
        let field = |f: Field| -> Result<Cow<'_, str>, &'static str> {
            let s = self.columns.get(&f).and_then(|c| fields.get(*c)).ok_or("too_few_columns")?;
            Ok(if self.decimal_comma && f != Field::Label { s.replace(',', ".").into() } else { Cow::Borrowed(s) })
        };
        let length = |f| self.lengths.metres(&field(f)?).ok_or("not_a_number");
        let number = |f| plain(&field(f)?).ok_or("not_a_number");
        let whole = |f| field(f)?.parse::<i64>().map_err(|_| "not_a_whole_number");
        let byte = |f| u8::try_from(whole(f)?).map_err(|_| "colour_out_of_range");
        let p = [length(Field::X)?, length(Field::Y)?, length(Field::Z)?];
        let mut a = PointAttrs::default();
        for channel in self.channels.iter() {
            match channel {
                Channel::Normal => {
                    let n = [number(Field::Nx)?, number(Field::Ny)?, number(Field::Nz)?];
                    a.normal = Some(doc::unit(n).ok_or("normal_without_direction")?);
                }
                Channel::Intensity => {
                    a.intensity = Some(number(Field::Intensity)? as f32).filter(|v| v.is_finite());
                    a.intensity.ok_or("intensity_out_of_range")?;
                }
                Channel::Colour => a.colour = Some([byte(Field::R)?, byte(Field::G)?, byte(Field::B)?]),
                Channel::ScannerId => {
                    a.scanner_id = Some(u32::try_from(whole(Field::ScannerId)?).map_err(|_| "scanner_out_of_range")?);
                }
                Channel::TimestampNs => a.timestamp_ns = Some(whole(Field::Timestamp)?),
                Channel::Quality => {
                    a.quality = Some(u16::try_from(whole(Field::Quality)?).map_err(|_| "quality_out_of_range")?);
                }
            }
        }
        Ok((p, a))
    }
}

fn channels(map: &ColumnMap) -> ChannelSet {
    [
        (Field::Nx, Channel::Normal),
        (Field::Intensity, Channel::Intensity),
        (Field::R, Channel::Colour),
        (Field::ScannerId, Channel::ScannerId),
        (Field::Timestamp, Channel::TimestampNs),
        (Field::Quality, Channel::Quality),
    ]
    .into_iter()
    .filter(|(f, _)| map.column(*f).is_some())
    .fold(ChannelSet::EMPTY, |s, (_, c)| s.with(c))
}

fn code(name: &'static str) -> Result<Code, IoError> {
    Code::new(name).map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "report_code" })
}

/// Comments and blank lines hold no row.
fn is_row(line: &str) -> bool {
    let line = line.trim();
    !(line.is_empty() || line.starts_with('#') || line.starts_with("//"))
}

impl Reader for AsciiReader {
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
        let Some(role) = given.role else {
            return Err(sink.reject("role_required", None, ["give the role nominal or actual".into()]));
        };
        let unit = sink.caller_unit().ok_or(IoError::UnitRequired)?;

        // The first row settles the delimiter, the headings and the columns.
        let mut lines = Lines::new();
        let mut fields = Vec::new();
        let mut held: Option<(String, Position)> = None;
        while let Some((line, at)) = lines.next(sink)? {
            if is_row(line) {
                held = Some((line.to_string(), at));
                break;
            }
        }
        let Some((first, first_at)) = held else {
            return Err(IoError::Malformed { at: start, reason: "no_points" });
        };
        let delimiter = given.delimiter.unwrap_or_else(|| Delimiter::of_row(&first, given.decimal_comma));
        split(&first, delimiter, &mut fields).map_err(|reason| IoError::Malformed { at: first_at, reason })?;
        let is_number = |s: &Cow<'_, str>| plain(&s.replace(',', ".")).is_some();
        let headings = given.header.unwrap_or_else(|| !fields.iter().any(is_number));
        let headings: Option<Vec<String>> = headings.then(|| fields.iter().map(|f| f.trim().to_string()).collect());
        let map = match (&given.map, &headings) {
            (Some(map), _) => ColumnMap::resolve(map, headings.as_deref()),
            (None, Some(headings)) => ColumnMap::propose(headings),
            (None, None) => Err("the table has no headings: give the columns, such as x=0,y=1,z=2".into()),
        };
        let map = match map {
            Ok(map) => map,
            Err(why) => return Err(sink.reject("mapping_required", Some(first_at), [why])),
        };
        let shown = map.to_string();
        report.metadata(code("mapping")?, &UntrustedText::new(&shown));
        report.metadata(code("delimiter")?, &UntrustedText::new(delimiter.as_str()));
        if given.map.is_none() && !given.confirm {
            report.warn(&code("mapping_not_confirmed")?, None, &UntrustedText::new(&shown));
            sink.report_only();
            return Ok(());
        }
        for (key, value) in [("mapping", shown.as_str()), ("delimiter", delimiter.as_str()), ("role", role.as_str())] {
            sink.declare(key, UntrustedText::new(value));
        }
        sink.declare("header", UntrustedText::new(if headings.is_some() { "true" } else { "false" }));
        if let Some(headings) = &headings {
            let unread = headings.iter().enumerate().filter(|(i, _)| !map.0.iter().any(|(_, c)| c == i));
            let unread: Vec<&str> = unread.map(|(_, h)| h.as_str()).collect();
            if !unread.is_empty() {
                report.warn(&code("columns_not_read")?, None, &UntrustedText::new(&unread.join(", ")));
            }
        }

        let row = Row {
            lengths: Lengths::new(unit),
            decimal_comma: given.decimal_comma,
            columns: map.0.iter().copied().collect(),
            channels: channels(&map),
        };
        let bad_row = TypeName::new("table.row").map_err(|_| IoError::Malformed { at: start, reason: "type_name" })?;
        let label = map.column(Field::Label);
        let mut names = label.map(|_| Vec::new());
        let mut points = PointSink::new(WORLD, SinkConfig::default());
        let scan = points.begin_scan(row.channels);
        let mut batch = PointBatch::default();
        let mut take = |line: &str, at, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder| {
            let mut fields = Vec::new();
            match split(line, delimiter, &mut fields).and_then(|()| row.point(&fields)) {
                Ok((p, a)) => {
                    if let (Some(names), Some(column)) = (&mut names, label) {
                        let Some(name) = fields.get(column) else {
                            return Err(IoError::Malformed { at, reason: "too_few_columns" });
                        };
                        sink.source().budget_mut().charge_alloc(name.len() as u64 + 24, at)?;
                        names.push(name.to_string());
                    }
                    batch.points.push(p);
                    if row.channels != ChannelSet::EMPTY {
                        batch.attrs.push(a);
                    }
                    if batch.points.len() == BATCH {
                        points.push(scan, &batch, sink.source().budget_mut(), at)?;
                        batch.points.clear();
                        batch.attrs.clear();
                    }
                    Ok(())
                }
                Err(reason) if given.skip_bad_rows => {
                    let pos = ReportPos::new(at).map_err(|_| IoError::Malformed { at, reason })?;
                    report.drop_item(&bad_row, pos, &code(reason)?, &UntrustedText::new(line));
                    Ok(())
                }
                Err(reason) => Err(IoError::Malformed { at, reason }),
            }
        };
        if headings.is_none() {
            take(&first, first_at, sink, report)?;
        }
        while let Some((line, at)) = lines.next(sink)? {
            if is_row(line) {
                take(line, at, sink, report)?;
            }
        }
        let end = Position::byte(sink.source().bytes_hashed());
        points.push(scan, &batch, sink.source().budget_mut(), end)?;
        let total = points.points(scan);
        if total == 0 {
            return Err(IoError::Malformed { at: end, reason: "no_points" });
        }
        let name = UntrustedText::new(if role == Role::Nominal { "nominal points" } else { "measured points" });
        doc::stage(points, sink, report, |_| Entity {
            name: name.clone(),
            labels: names.take(),
            meta: CloudMeta { role: Some(role), ..CloudMeta::default() },
        })?;
        if let Ok(kind) = TypeName::new("cloud.point") {
            report.count(&kind, total);
        }
        Ok(())
    }
}
