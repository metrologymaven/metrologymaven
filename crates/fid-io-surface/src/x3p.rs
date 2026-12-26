//! ISO 25178-72 `.x3p` surfaces and profiles.
//!
//! Documents:
//! - ISO 25178-72:2017, clauses 4.2 and 5.3 to 5.5, and ISO 25178-72:2017/Amd 1:2020, clauses
//!   5.5.3.1, 5.5.3.3, 5.5.3.5, 5.5.5.2.2 and 5.5.5.3.5 (public previews).
//! - openGPS wiki, "X3p" and "Iso5436_2.xsd", <https://sourceforge.net/p/open-gps/mwiki/X3p/> and
//!   <https://sourceforge.net/p/open-gps/mwiki/Iso5436_2.xsd/>.
//! - x3pio documentation, "x3p Format", <https://aschet.github.io/x3pio/format.html>.
//! - The names `PointDataLink` and `MD5ChecksumPointData` come from the sample files the openGPS
//!   consortium publishes, <https://sourceforge.net/projects/open-gps/files/Sample-Files/>.
//!
//! What they say and this reader does:
//! - A ZIP archive with `main.xml` and an MD5 checksum file in its root. A checksum that does not
//!   match is refused, for `main.xml` and for the point data.
//! - All lengths are metres. `u` runs fastest, then `v`, then `w`. An incremental axis stores
//!   nothing; an absolute axis stores numbers to be multiplied by its `Increment`, plus `Offset`.
//! - Data types `I`, `L`, `F`, `D` are 16- and 32-bit integers and 32- and 64-bit floats, little
//!   endian. A missing point is NaN, or an empty `Datum` in text.
//!
//! Orientation: Amendment 1 defines a right-handed system with `y = v - 1`, so the first stored row
//! is the **bottom** one and this reader turns the rows around. Older revisions do not define it:
//! the file order is kept and marked [`RowOrder::FileOrderUnverified`].
//!
//! Refused, with a reason: point clouds, absolute X or Y axes (no regular grid), rotated data, more
//! than one layer, and files with a validity bit field, because no document that could be read
//! names the XML element that links it.
//!
//! A `main.xml` whose root element has no namespace is refused, as in a sample of the x3ptools package.
//!
//! Left open by the documents `[unverified]`, and said in the metadata of the map or profile:
//! - an absent or empty `Offset` is read as zero (`unverified.offset`);
//! - an entry of the archive that nothing in `main.xml` links may be a validity bit field under
//!   another name or an extension of the vendor: it is counted, not read
//!   (`unverified.other_entries`).

use std::collections::BTreeMap;

use fid_io_reg::{Budget, IoError, LimitRequest, Position, Principal};
use fid_xml::{EventKind, XmlError, XmlReader};

use crate::read::{bad, build_heights, byte_len, count, finite, height, positive, take, Meta};
use crate::zip::Archive;
use crate::{checked_grid_cells, md5, HeightSign, Profile1D, RowOrder, SurfaceData, SurfaceFormat, SurfaceMap};

const NAMESPACE: &str = "http://www.opengps.eu/2008/ISO5436_2";
const MAX_XML: usize = 1 << 28;
const DATUM: &str = "Record3/DataList/Datum";

/// Text of the leaf elements by path below the root, and the inline points.
#[derive(Default)]
struct Document {
    leaves: BTreeMap<String, (String, Position)>,
    data: Vec<Option<f64>>,
}

impl Document {
    fn get(&self, path: &str) -> Option<(&str, Position)> {
        self.leaves.get(path).map(|(text, at)| (text.trim(), *at))
    }

    fn need(&self, path: &str, reason: &'static str) -> Result<(&str, Position), IoError> {
        self.get(path).ok_or(bad(0, reason))
    }
}

fn xml_error(e: XmlError) -> IoError {
    let at = e.position().unwrap_or(Position::byte(0));
    match e {
        XmlError::Harness(io) => io,
        // The reader's own caps (depth, name length, attributes) lie far above this schema.
        XmlError::LimitExceeded { .. } => IoError::Malformed { at, reason: "x3p_xml_limit_exceeded" },
        _ => IoError::Malformed { at, reason: "x3p_bad_xml" },
    }
}

fn parse_xml(data: &[u8], budget: &mut Budget) -> Result<Document, IoError> {
    // The XML reader owns its budget: give it what is left and charge back what it used.
    let limits = budget.limits();
    let request = LimitRequest::default()
        .alloc(limits.alloc().saturating_sub(budget.alloc_used()))
        .elements(limits.elements().saturating_sub(budget.elements_used()))
        .depth(limits.depth())
        .bytes(limits.bytes())
        .wall_ms(limits.wall_ms());
    let mut xml = XmlReader::new(fid_io_reg::BoundedSource::new(data, Budget::new(Principal::Script, &request)?));
    let mut doc = Document::default();
    let mut path: Vec<String> = Vec::new();
    let mut root = false;
    let mut text = String::new();
    let mut leaf = false;
    while let Some(event) = xml.next_event().map_err(xml_error)? {
        let at = event.pos;
        let err = |reason| IoError::Malformed { at, reason };
        match event.kind {
            EventKind::Start(e) => {
                if root {
                    budget.charge_alloc(e.name.local.len() as u64, at)?;
                    path.push(e.name.local);
                } else if e.name.local == "ISO5436_2" && e.name.ns.as_deref() == Some(NAMESPACE) {
                    root = true;
                } else {
                    return Err(err("x3p_unknown_root_element"));
                }
                text.clear();
                leaf = true;
            }
            EventKind::Text(t) | EventKind::CData(t) if leaf => {
                budget.charge_alloc(t.len() as u64, at)?;
                text.push_str(t.raw());
            }
            EventKind::End { .. } => {
                let name = path.join("/");
                path.pop();
                if !std::mem::take(&mut leaf) {
                    continue;
                }
                if name == DATUM {
                    budget.charge_elements(1, at)?;
                    budget.charge_alloc(2 * std::mem::size_of::<Option<f64>>() as u64, at)?;
                    let datum = text.trim();
                    // Several coordinates: the point carries its own X or Y.
                    if datum.contains(';') {
                        return Err(err("x3p_irregular_grid"));
                    }
                    let value = if datum.is_empty() { None } else { Some(datum.parse::<f64>()) };
                    let value = value.transpose().map_err(|_| err("x3p_bad_datum"))?;
                    doc.data.push(value.filter(|v| !v.is_nan()));
                    continue;
                }
                budget.charge_alloc(96 + name.len() as u64, at)?;
                let reading = !name.is_empty() && NEEDED.iter().any(|n| name.starts_with(n));
                if doc.leaves.insert(name, (std::mem::take(&mut text), at)).is_some() && reading {
                    return Err(err("x3p_duplicate_element"));
                }
            }
            _ => {}
        }
    }
    budget.charge_alloc(xml.budget().alloc_used(), Position::byte(0))?;
    budget.charge_elements(xml.budget().elements_used(), Position::byte(0))?;
    Ok(doc)
}

/// Elements whose value this reader uses; none may come twice.
const NEEDED: [&str; 5] =
    ["Record1/", "Record3/MatrixDimension/", "Record3/DataLink/", "Record3/ListDimension", "Record4/"];

/// Keys of the metadata and the elements of `Record2` they come from.
const METADATA: [(&str, &str); 10] = [
    ("date", "Record2/Date"),
    ("creator", "Record2/Creator"),
    ("instrument.manufacturer", "Record2/Instrument/Manufacturer"),
    ("instrument.model", "Record2/Instrument/Model"),
    ("instrument.serial", "Record2/Instrument/Serial"),
    ("instrument.version", "Record2/Instrument/Version"),
    ("calibration_date", "Record2/CalibrationDate"),
    ("probing_system.type", "Record2/ProbingSystem/Type"),
    ("probing_system.identification", "Record2/ProbingSystem/Identification"),
    ("comment", "Record2/Comment"),
];

struct Axis {
    absolute: bool,
    increment: f64,
    offset: f64,
    offset_stated: bool,
}

fn axis(doc: &Document, name: &str) -> Result<Axis, IoError> {
    let field = |leaf: &str| format!("Record1/Axes/{name}/{leaf}");
    let (kind, at) = doc.need(&field("AxisType"), "x3p_missing_axis_type")?;
    let absolute = match kind {
        "I" => false,
        "A" => true,
        _ => return Err(IoError::Malformed { at, reason: "x3p_bad_axis_type" }),
    };
    let (text, at) = doc.need(&field("Increment"), "x3p_missing_increment")?;
    let increment = positive(text, at, "x3p_bad_increment")?;
    let (offset, offset_stated) = match doc.get(&field("Offset")) {
        None | Some(("", _)) => (0.0, false),
        Some((text, at)) => (finite(text, at, "x3p_bad_offset")?, true),
    };
    Ok(Axis { absolute, increment, offset, offset_stated })
}

/// The first stored row is the bottom one (Amendment 1), or not defined (older revisions).
fn bottom_first(doc: &Document) -> Result<bool, IoError> {
    let (text, at) = doc.need("Record1/Revision", "x3p_missing_revision")?;
    // Files differ in blanks and dashes: `ISO5436 - 2000`, `ISO 5436:2000`.
    let name: String = text.chars().filter(|c| c.is_ascii_graphic()).collect();
    if name.starts_with("ISO5436") {
        Ok(false)
    } else if name == "ISO25178-72:2017/DAM1" {
        Ok(true)
    } else {
        Err(IoError::Malformed { at, reason: "x3p_unknown_revision" })
    }
}

fn refuse_rotation(doc: &Document) -> Result<(), IoError> {
    for (path, (text, at)) in &doc.leaves {
        if let Some(cell) = path.strip_prefix("Record1/Axes/Rotation/") {
            let identity = if matches!(cell, "r11" | "r22" | "r33") { 1.0 } else { 0.0 };
            if finite(text.trim(), *at, "x3p_bad_rotation")? != identity {
                return Err(IoError::Malformed { at: *at, reason: "x3p_rotation_not_supported" });
            }
        }
    }
    Ok(())
}

/// The stored numbers, before scaling.
enum Points {
    Text(Vec<Option<f64>>),
    Binary { bytes: Vec<u8>, kind: u8, width: usize },
}

impl Points {
    fn get(&self, i: usize) -> Result<Option<f64>, IoError> {
        match self {
            Points::Text(v) => Ok(v.get(i).copied().flatten()),
            Points::Binary { bytes, kind, width } => {
                let off = i * width;
                let v = match kind {
                    b'I' => f64::from(i16::from_le_bytes(take(bytes, off)?)),
                    b'L' => f64::from(i32::from_le_bytes(take(bytes, off)?)),
                    b'F' => f64::from(f32::from_le_bytes(take(bytes, off)?)),
                    _ => f64::from_le_bytes(take(bytes, off)?),
                };
                Ok(Some(v).filter(|v| !v.is_nan()))
            }
        }
    }
}

fn points(doc: &mut Document, zip: &Archive<'_>, n: usize, budget: &mut Budget) -> Result<Points, IoError> {
    let Some((link, _)) = doc.get("Record3/DataLink/PointDataLink") else {
        if doc.data.len() != n {
            return Err(bad(0, "x3p_wrong_number_of_points"));
        }
        return Ok(Points::Text(std::mem::take(&mut doc.data)));
    };
    let extra = |p: &&String| {
        p.strip_prefix("Record3/DataLink/").is_some_and(|c| c != "PointDataLink" && c != "MD5ChecksumPointData")
    };
    if let Some(path) = doc.leaves.keys().find(extra) {
        let at = doc.get(path).map_or(Position::byte(0), |(_, at)| at);
        return Err(IoError::Malformed { at, reason: "x3p_undocumented_validity_link" });
    }
    if !doc.data.is_empty() {
        return Err(bad(0, "x3p_list_and_link"));
    }
    if zip.has("bindata/valid.bin") {
        return Err(bad(0, "x3p_undocumented_validity_link"));
    }
    let (kind, at) = doc.need("Record1/Axes/CZ/DataType", "x3p_missing_data_type")?;
    let (kind, width) = match kind {
        "I" => (b'I', 2),
        "L" => (b'L', 4),
        "F" => (b'F', 4),
        "D" => (b'D', 8),
        _ => return Err(IoError::Malformed { at, reason: "x3p_bad_data_type" }),
    };
    let size = byte_len(n, width, 0)?;
    let bytes = zip.read(link, size, budget)?;
    if bytes.len() != size {
        return Err(bad(0, "x3p_wrong_number_of_points"));
    }
    if let Some((hex, at)) = doc.get("Record3/DataLink/MD5ChecksumPointData") {
        if !md5::matches(&bytes, hex.as_bytes()) {
            return Err(IoError::Malformed { at, reason: "x3p_point_data_checksum_mismatch" });
        }
    }
    Ok(Points::Binary { bytes, kind, width })
}

/// Parses an `.x3p` file into SI metres under `budget`.
pub fn parse_x3p(bytes: &[u8], budget: &mut Budget) -> Result<SurfaceData, IoError> {
    budget.charge_bytes(bytes.len() as u64)?;
    let zip = Archive::open(bytes, budget)?;
    let main = zip.read("main.xml", MAX_XML, budget)?;
    let mut doc = parse_xml(&main, budget)?;
    let (checksum_file, at) = doc.need("Record4/ChecksumFile", "x3p_missing_checksum_file")?;
    let sum = zip.read(checksum_file, 4096, budget)?;
    if !md5::matches(&main, sum.get(..32).unwrap_or_default()) {
        return Err(IoError::Malformed { at, reason: "x3p_main_xml_checksum_mismatch" });
    }

    let bottom_first = bottom_first(&doc)?;
    let is_profile = match doc.need("Record1/FeatureType", "x3p_missing_feature_type")? {
        ("PRF", _) => true,
        ("SUR", _) => false,
        ("PCL", at) => return Err(IoError::Malformed { at, reason: "x3p_point_cloud_is_not_a_map" }),
        (_, at) => return Err(IoError::Malformed { at, reason: "x3p_bad_feature_type" }),
    };
    let (x, y, z) = (axis(&doc, "CX")?, axis(&doc, "CY")?, axis(&doc, "CZ")?);
    if x.absolute || y.absolute {
        return Err(bad(0, "x3p_irregular_grid"));
    }
    if !z.absolute {
        return Err(bad(0, "x3p_bad_axis_type"));
    }
    refuse_rotation(&doc)?;
    let size = |name: &str| {
        let (text, at) = doc.need(&format!("Record3/MatrixDimension/{name}"), "x3p_missing_matrix_dimension")?;
        count(text, at, "x3p_bad_matrix_dimension")
    };
    let (nx, ny, layers) = (size("SizeX")?, size("SizeY")?, size("SizeZ")?);
    if layers != 1 {
        return Err(bad(0, "x3p_more_than_one_layer"));
    }
    if is_profile && ny != 1 {
        return Err(bad(0, "x3p_profile_with_rows"));
    }
    let n = checked_grid_cells(nx, ny, Position::byte(0))?;

    let mut meta = Meta::default();
    for (key, path) in METADATA {
        if let Some((text, at)) = doc.get(path) {
            meta.put(budget, at, key, text.as_bytes())?;
        }
    }
    let start = Position::byte(0);
    if [&x, &y, &z].iter().any(|a| !a.offset_stated) {
        meta.put(budget, start, "unverified.offset", b"an axis states no offset; read as zero")?;
    }
    let link = doc.get("Record3/DataLink/PointDataLink").map_or("", |(link, _)| link);
    let known = ["main.xml", checksum_file, link];
    let others = zip.files().filter(|name| !known.iter().any(|k| k.as_bytes() == *name)).count();
    if others > 0 {
        let doubt = format!("{others} entries of the archive are not linked and not read; one may mark points as void");
        meta.put(budget, start, "unverified.other_entries", doubt.as_bytes())?;
    }
    let points = points(&mut doc, &zip, n, budget)?;
    let (width, rows) = (nx as usize, ny as usize);
    let heights_m = build_heights(n, Position::byte(0), budget, |i| {
        let source = if bottom_first { (rows - 1 - i / width) * width + i % width } else { i };
        match points.get(source)? {
            Some(v) => height(v * z.increment + z.offset, Position::byte(0)),
            None => Ok(None),
        }
    })?;
    if is_profile {
        return Ok(SurfaceData::Profile(Profile1D {
            format: SurfaceFormat::X3p,
            dx_m: x.increment,
            x_offset_m: x.offset,
            sign: HeightSign::Stated,
            heights_m,
            metadata: meta.0,
        }));
    }
    Ok(SurfaceData::Map(SurfaceMap {
        format: SurfaceFormat::X3p,
        nx,
        ny,
        dx_m: x.increment,
        dy_m: y.increment,
        x_offset_m: x.offset,
        y_offset_m: y.offset,
        row_order: if bottom_first { RowOrder::TopFirst } else { RowOrder::FileOrderUnverified },
        sign: HeightSign::Stated,
        heights_m,
        metadata: meta.0,
    }))
}
