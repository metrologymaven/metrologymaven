//! `export.cloud_e57@1` (`IO.CLOUD.E57.WRITE`): each point cloud becomes one scan, with the points
//! as they are stored and the place of its scanner beside them.

use super::FORMAT;
use crate::doc::Pose;
use crate::stream::{AttributeId, AttributeSelection, AttributeType, FormatCapabilities, TempDir};
use fid_canon::CValue;
use fid_geo_ooc::ChannelSet;
use fid_geo_types::PointCloud;
use fid_io_e57::cvec::{CvecError, CvecWriter, FieldColumn, RecordBatch};
use fid_io_e57::xml::{
    scan_tree, write_tree, CartesianBounds, ColorLimits, FieldDesc, FieldKind, Key, Precision, Scalar, ScalarRange,
    ScanDesc, SectionRef, XmlText,
};
use fid_io_e57::{LogicalWriter, PhysError, DEFAULT_PAGE_SIZE};
use fid_io_reg::env::export::{ByteSink, ExportCommand, ExportError, Writer};
use fid_io_reg::prov::VersionToken;
use fid_io_reg::report::{FormatId, ReportBuilder, ReportText, TypeName};
use fid_io_reg::{IoError, Position, UntrustedText};
use fid_uuid::{uuid_v5, Uuid};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom};

/// The most scans of one file.
pub const MAX_SCANS: usize = 10_000;
const BATCH: usize = 1 << 16;
/// The namespace of the scan and file GUIDs of this writer.
const SPACE: Uuid = Uuid::from_bytes(*b"fid-cloud-e57-v1");

/// What an E57 point holds.
const HELD: FormatCapabilities = FormatCapabilities {
    supported: &[(AttributeId::Intensity, AttributeType::F32), (AttributeId::Colour, AttributeType::U8x3)],
};

/// A cloud to write: the points in the coordinates of its scanner, and the place of the scanner.
#[derive(Debug, Clone)]
pub struct ScanExport {
    pub cloud: PointCloud,
    pub pose: Option<Pose>,
    pub name: String,
}

/// `export.cloud_e57@1`.
pub fn export_command() -> Result<ExportCommand<E57Out>, ExportError> {
    ExportCommand::new(E57Out::new()?, &[])
}

/// The writer of E57 files as an export.
#[derive(Debug, Clone)]
pub struct E57Out {
    format: FormatId,
    version: VersionToken,
}
impl E57Out {
    pub fn new() -> Result<E57Out, ExportError> {
        Ok(E57Out {
            format: FormatId::new(FORMAT).map_err(|_| ExportError::Internal("E57 format"))?,
            version: VersionToken::new("1.1.0").map_err(|_| ExportError::Internal("E57 version"))?,
        })
    }
}

fn given(v: &CValue) -> Result<Option<Vec<AttributeId>>, &'static str> {
    const WRONG: &str = "attributes: not the name of a point attribute";
    let CValue::Obj(o) = v else { return Err("options must be an object") };
    let mut found = None;
    for (key, value) in o {
        let ("attributes", CValue::Arr(items)) = (key.as_str(), value) else {
            return Err("unknown option of an E57 export");
        };
        let known = |v: &CValue| if let CValue::Str(s) = v { AttributeId::from_wire(s) } else { None };
        found = Some(items.iter().map(known).collect::<Option<Vec<_>>>().ok_or(WRONG)?);
    }
    Ok(found)
}

/// The attributes to write, and those of the cloud that are left out.
fn plan(cloud: &PointCloud, given: Option<&Vec<AttributeId>>) -> (AttributeSelection, Vec<AttributeId>) {
    match given {
        Some(columns) => (AttributeSelection { columns: columns.clone() }, Vec::new()),
        None => AttributeSelection::all_of(cloud, &HELD),
    }
}

/// The unit quaternion (w, x, y, z) of a rotation: from its largest component, which no rounding
/// makes small.
fn quaternion([[a, b, c], [d, e, f], [g, h, i]]: &[[f64; 3]; 3]) -> Option<[f64; 4]> {
    // Four times each product of the largest component with the others.
    let all = [
        [1.0 + a + e + i, h - f, c - g, d - b],
        [h - f, 1.0 + a - e - i, b + d, c + g],
        [c - g, b + d, 1.0 - a + e - i, f + h],
        [d - b, c + g, f + h, 1.0 - a - e + i],
    ];
    let largest = all.iter().enumerate().max_by(|(m, x), (n, y)| x[*m].total_cmp(&y[*n]))?.1;
    let norm = fid_num::red::norm2(largest).ok().filter(|n| *n > 0.0 && n.is_finite())?;
    // The same rotation has two quaternions: the one with w >= 0.
    let sign = if largest[0] < 0.0 { -1.0 } else { 1.0 };
    Some(largest.map(|v| v / norm * sign + 0.0))
}

fn scalar(v: f64) -> Scalar {
    Scalar::Float(v)
}
const BYTE: ScalarRange = ScalarRange { minimum: Scalar::Integer(0), maximum: Scalar::Integer(255) };

fn prototype(intensity: bool, colour: bool) -> Vec<FieldDesc> {
    let float = |precision| FieldKind::Float { precision: Some(precision), minimum: None, maximum: None };
    let mut fields: Vec<(&str, FieldKind)> =
        ["cartesianX", "cartesianY", "cartesianZ"].map(|n| (n, float(Precision::Double))).into();
    if intensity {
        fields.push(("intensity", float(Precision::Single)));
    }
    if colour {
        let byte = FieldKind::Integer { minimum: Some(0), maximum: Some(255) };
        fields.extend(["colorRed", "colorGreen", "colorBlue"].map(|n| (n, byte)));
    }
    fields.into_iter().map(|(n, kind)| FieldDesc { name: Key::new(n), kind }).collect()
}

fn bad(reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(0), reason }
}
fn phys(e: PhysError) -> IoError {
    match e {
        PhysError::Io { kind, at } => IoError::Io { kind, at: Position::byte(at) },
        _ => bad("e57_layout"),
    }
}
fn records(e: CvecError) -> IoError {
    match e {
        CvecError::Phys(e) => phys(e),
        _ => bad("e57_records"),
    }
}

/// The least and the largest of a column.
fn range(values: impl Iterator<Item = f64>) -> [f64; 2] {
    let [low, high] = values.fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], v| [a.min(v), b.max(v)]);
    [low + 0.0, high + 0.0]
}

/// The points of a cloud as one section of the file.
fn section(
    out: &mut LogicalWriter<BufWriter<File>>,
    cloud: &PointCloud,
    fields: &[FieldDesc],
    [intensity, colour]: [bool; 2],
) -> Result<SectionRef, IoError> {
    let n = cloud.x().len();
    let mut writer = CvecWriter::new(out, fields, n as u64).map_err(records)?;
    let mut from = 0;
    while from < n {
        let part = from..n.min(from + BATCH);
        let short = || bad("columns_of_different_length");
        let mut columns = Vec::with_capacity(fields.len());
        for axis in [cloud.x(), cloud.y(), cloud.z()] {
            columns.push(FieldColumn::F64(axis.get(part.clone()).ok_or_else(short)?.to_vec()));
        }
        if let Some(values) = cloud.attributes().intensity.as_ref().filter(|_| intensity) {
            columns.push(FieldColumn::F32(values.get(part.clone()).ok_or_else(short)?.to_vec()));
        }
        if let Some(values) = cloud.attributes().colour.as_ref().filter(|_| colour) {
            let values = values.get(part.clone()).ok_or_else(short)?;
            columns.extend((0..3).map(|k| FieldColumn::I64(values.iter().map(|c| i64::from(c[k])).collect())));
        }
        writer.push(&RecordBatch { fields: columns }).map_err(records)?;
        from = part.end;
    }
    writer.finish().map_err(records)
}

impl Writer for E57Out {
    type Source = [ScanExport];

    fn format(&self) -> &FormatId {
        &self.format
    }
    fn version(&self) -> &VersionToken {
        &self.version
    }
    fn options(&self, v: &CValue) -> Result<CValue, &'static str> {
        given(v).map(|_| v.clone())
    }

    fn check_source(&self, scans: &[ScanExport], opts: &CValue) -> Result<(), ExportError> {
        let given = given(opts).map_err(ExportError::BadOptions)?;
        let refuse = |code, what: &str| ExportError::Diagnostic {
            code,
            record: ReportText::new(&UntrustedText::new(what)),
            target: FORMAT,
        };
        if scans.is_empty() || scans.len() > MAX_SCANS {
            return Err(refuse("scan_count", "an E57 export has 1 to 10000 clouds"));
        }
        for scan in scans {
            let (selection, _) = plan(&scan.cloud, given.as_ref());
            selection
                .check(&HELD, ChannelSet::of(scan.cloud.attributes()))
                .map_err(|e| refuse(e.code(), &format!("{}: {}", scan.name, e.attribute().as_str())))?;
        }
        Ok(())
    }

    fn write(
        &self,
        scans: &[ScanExport],
        opts: &CValue,
        sink: &mut dyn ByteSink,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let given = given(opts).map_err(bad)?;
        // The format refers back to the start of the file, and an export is written once from end to end.
        let io = |e: std::io::Error| IoError::Io { kind: e.kind(), at: Position::byte(0) };
        let dir = TempDir::new().map_err(io)?;
        let mut open = OpenOptions::new();
        let made = open.read(true).write(true).create_new(true).open(dir.path().join("made")).map_err(io)?;
        let mut out = LogicalWriter::new(BufWriter::new(made), DEFAULT_PAGE_SIZE).map_err(phys)?;
        let mut described = Vec::with_capacity(scans.len());
        let mut guids = Vec::new();
        for (index, scan) in scans.iter().enumerate() {
            let (selection, lost) = plan(&scan.cloud, given.as_ref());
            for a in &lost {
                report.lossy(&TypeName::new(a.as_str()).map_err(|_| bad("attribute_name"))?);
            }
            let has = [AttributeId::Intensity, AttributeId::Colour].map(|a| selection.columns.contains(&a));
            let prototype = prototype(has[0], has[1]);
            let points = section(&mut out, &scan.cloud, &prototype, has)?;
            let pose = match &scan.pose {
                Some(p) => {
                    Some(fid_io_e57::xml::Pose { q: quaternion(&p.r).ok_or(bad("pose"))?, t: p.t.map(|v| v + 0.0) })
                }
                None => None,
            };
            // The same clouds give the same file, and two scans of one file never the same GUID.
            let mut seed = fid_geo_types::digest_point_cloud(&scan.cloud).to_bytes().to_vec();
            for v in pose.iter().flat_map(|p| p.q.iter().chain(&p.t)) {
                seed.extend(v.to_bits().to_be_bytes());
            }
            seed.extend((index as u64).to_be_bytes());
            seed.extend(scan.name.as_bytes());
            let guid = uuid_v5(&SPACE, &seed).to_string();
            guids.extend(guid.as_bytes());
            let intensity = scan.cloud.attributes().intensity.as_ref().filter(|_| has[0]);
            let axis = |values: &[f64]| range(values.iter().copied());
            described.push(ScanDesc {
                guid: XmlText::new(&format!("{{{guid}}}")),
                name: Some(XmlText::new(&scan.name)),
                description: None,
                pose,
                points,
                prototype,
                codecs: 0,
                cartesian_bounds: Some(CartesianBounds {
                    x: axis(scan.cloud.x()),
                    y: axis(scan.cloud.y()),
                    z: axis(scan.cloud.z()),
                }),
                spherical_bounds: None,
                intensity_limits: intensity.map(|values| {
                    let [minimum, maximum] = range(values.iter().map(|v| f64::from(*v))).map(scalar);
                    ScalarRange { minimum, maximum }
                }),
                color_limits: has[1].then_some(ColorLimits { red: BYTE, green: BYTE, blue: BYTE }),
            });
        }
        let file = XmlText::new(&format!("{{{}}}", uuid_v5(&SPACE, &guids)));
        let tree = scan_tree(&file, &[], &described).map_err(|_| bad("e57_description"))?;
        let xml = write_tree(&tree).map_err(|_| bad("e57_description"))?;
        let at = out.physical_position().ok_or(bad("file_too_large"))?;
        out.append(&xml).map_err(phys)?;
        let (made, _) = out.finish(at, xml.len() as u64).map_err(phys)?;
        let mut made = made.into_inner().map_err(|e| io(e.into_error()))?;
        made.seek(SeekFrom::Start(0)).map_err(io)?;
        let mut chunk = vec![0; 256 << 10];
        loop {
            match made.read(&mut chunk).map_err(io)? {
                0 => return Ok(()),
                n => sink.write_bytes(chunk.get(..n).unwrap_or_default())?,
            }
        }
    }
}
