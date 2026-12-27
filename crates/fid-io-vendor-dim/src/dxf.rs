//! AutoCAD DXF, ASCII form: `POINT`, `LINE`, `CIRCLE`, `ARC`, `3DFACE`, `LWPOLYLINE` and
//! `POLYLINE` of the `ENTITIES` section.
//!
//! # Documents
//!
//! Autodesk, "AutoCAD 2018 DXF Reference",
//! `https://help.autodesk.com/cloudhelp/2018/ENU/AutoCAD-DXF/files/GUID-<id>.htm`, topics:
//!
//! | Topic | id |
//! |---|---|
//! | Group code value types | `2553CF98-44F6-4828-82DD-FE3BC7448113` |
//! | Header variables (`$INSUNITS`, `$ACADVER`) | `A85E8E67-27CD-4C59-BE61-4DC9FADBE74A` |
//! | Common group codes for entities | `3610039E-27D1-4E23-B6D3-7E60B22BB5BD` |
//! | `POINT` | `9C6AD32D-769D-4213-85A4-CA9CCB5C5317` |
//! | `LINE` | `FCEF5726-53AE-4C43-B4EA-C84EB8686A66` |
//! | `CIRCLE` | `8663262B-222C-414D-B133-4A8506A27C18` |
//! | `ARC` | `0B14D8F1-0EBA-44BF-9108-57D8CE614BC8` |
//! | `3DFACE` | `747865D5-51F0-45F2-BEFE-9572DBC5B151` |
//! | `LWPOLYLINE` | `748FC305-F3F2-4F74-825A-61F04D757A50` |
//! | `POLYLINE` | `ABF6B778-BE20-4B49-9B58-A94E64CEFFF3` |
//! | `VERTEX` | `0741E831-599E-4CBF-91E1-8ADBCFD6556D` |
//! | Object coordinate systems (OCS) | `D99F1509-E4E4-47A3-8691-92EA07DC88F5` |
//! | Arbitrary axis algorithm | `E19E5B42-0CC7-4EBA-B29F-5E1D595149EE` |
//! | Binary DXF | `FC1C3C69-DBC2-49E4-893A-000D6538C0FE` |
//!
//! The `ARC` topic does not say which way an arc runs. That it runs counter-clockwise about
//! the extrusion direction from the start to the end angle is taken from the documentation
//! text of the ezdxf project, "Arc", <https://ezdxf.readthedocs.io/en/stable/dxfentities/arc.html>.
//!
//! # Reading
//!
//! - **Unit.** `$INSUNITS` names it. If it is missing or 0 (unitless) the caller must give
//!   one, else `unit_required`; `$MEASUREMENT` is not used as a hint. A unit this workspace
//!   has no exact factor for is refused.
//! - **Extrusion direction.** Circles, arcs and plane polylines are written in object
//!   coordinates and are turned into world coordinates by the arbitrary axis algorithm.
//!   Points, lines, faces and 3D polylines are in world coordinates already.
//! - **Counted, not read** ([`GeometrySet::skipped`]): every other entity by its name;
//!   everything in `BLOCKS` as `BLOCKS/<name>` (an `INSERT` is counted and not expanded);
//!   entities in paper space and invisible ones; polygon meshes, polyface meshes and polylines
//!   with fitted curves or splines; any entity but an `LWPOLYLINE` with a non-zero elevation in
//!   group 38, whose use the entity's topic does not describe. [`GeometrySet::notes`] says why.
//! - **Noted** ([`GeometrySet::notes`]): thickness and widths of carried entities, and a Z
//!   that is not written and read as 0.
//! - **Binary DXF** is documented but not read: [`DimError::UnsupportedVariant`].

use std::collections::BTreeMap;

use fid_geo_frame::LengthUnit;
use fid_io_reg::{Budget, IoError, Position};

use crate::geometry::PolylineVertex;
use crate::text::{end_of, malformed, number_at, push, tally, untrusted, Lines};
use crate::{DecodeOptions, DimError, DimFormat, FileUnit, GeomEntity, GeomShape, GeometrySet};

/// The sentinel of a binary DXF file.
const BINARY_SENTINEL: &[u8] = b"AutoCAD Binary DXF\r\n\x1a\0";

/// Why an entity with an elevation of its own in group 38 is not read.
const ELEVATED: &str = "elevation_in_group_38";

/// One group: a code line and its value line.
#[derive(Clone, Copy)]
struct Group<'a> {
    code: i32,
    value: &'a [u8],
    at: Position,
}

struct Groups<'a> {
    lines: Lines<'a>,
    end: Position,
    peeked: Option<Group<'a>>,
}

impl<'a> Groups<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Groups { lines: Lines::new(bytes), end: end_of(bytes), peeked: None }
    }

    /// The next group that is not a comment (code 999); used only on bounded 4 KiB detection heads.
    fn next_unbudgeted(&mut self) -> Result<Group<'a>, IoError> {
        if let Some(g) = self.peeked.take() {
            return Ok(g);
        }
        loop {
            let truncated = IoError::TruncatedFile { at: self.end };
            let code = self.lines.next().ok_or(truncated.clone())?;
            let value = self.lines.next().ok_or(truncated)?;
            let number = std::str::from_utf8(code.bytes)
                .ok()
                .and_then(|t| t.trim().parse::<i32>().ok())
                .filter(|c| (-5..=1071).contains(c))
                .ok_or(malformed(code.at, "dxf_bad_group_code"))?;
            if number != 999 {
                return Ok(Group { code: number, value: value.bytes, at: value.at });
            }
        }
    }

    /// The next group that is not a comment (code 999), charging the budget for every group read
    /// (including `999` comment pairs) so skipped loops cannot bypass element or wall-time limits.
    fn next_budgeted(&mut self, budget: &mut Budget) -> Result<Group<'a>, IoError> {
        if let Some(g) = self.peeked.take() {
            return Ok(g);
        }
        loop {
            let truncated = IoError::TruncatedFile { at: self.end };
            let code = self.lines.next().ok_or(truncated.clone())?;
            let value = self.lines.next().ok_or(truncated)?;
            budget.charge_elements(1, code.at)?;
            let number = std::str::from_utf8(code.bytes)
                .ok()
                .and_then(|t| t.trim().parse::<i32>().ok())
                .filter(|c| (-5..=1071).contains(c))
                .ok_or(malformed(code.at, "dxf_bad_group_code"))?;
            if number != 999 {
                return Ok(Group { code: number, value: value.bytes, at: value.at });
            }
        }
    }

    fn put_back(&mut self, g: Group<'a>) {
        self.peeked = Some(g);
    }
}

/// True if the first group that is not a comment opens a section, or for a binary DXF.
pub(crate) fn looks_like_dxf(head: &[u8]) -> bool {
    if head.starts_with(BINARY_SENTINEL) {
        return true;
    }
    Groups::new(head).next_unbudgeted().is_ok_and(|g| g.code == 0 && g.value.trim_ascii() == b"SECTION")
}

/// Parses the entities of an ASCII DXF file.
pub fn parse_dxf(bytes: &[u8], options: &DecodeOptions, budget: &mut Budget) -> Result<GeometrySet, DimError> {
    budget.charge_bytes(bytes.len() as u64)?;
    if bytes.starts_with(BINARY_SENTINEL) {
        return Err(DimError::UnsupportedVariant { format: DimFormat::AutoCadDxf, variant: "binary_dxf" });
    }
    let mut groups = Groups::new(bytes);
    let mut header = Header::default();
    let mut metadata = BTreeMap::new();
    let mut before = Tallies::default();
    let mut set: Option<GeometrySet> = None;
    let mut header_seen = false;
    loop {
        let g = groups.next_budgeted(budget)?;
        match (g.code, g.value.trim_ascii()) {
            (0, b"EOF") => break,
            (0, b"SECTION") => {}
            _ => return Err(malformed(g.at, "dxf_expected_section").into()),
        }
        let name = groups.next_budgeted(budget)?;
        if name.code != 2 {
            return Err(malformed(name.at, "dxf_section_without_name").into());
        }
        match name.value.trim_ascii() {
            b"HEADER" => {
                if set.is_some() || header_seen {
                    return Err(malformed(name.at, "dxf_header_out_of_place").into());
                }
                header_seen = true;
                header = read_header(&mut groups, budget)?;
                if let Some(v) = header.version {
                    metadata.insert("acadver".to_string(), untrusted(v, budget, name.at)?);
                }
            }
            b"ENTITIES" => {
                if set.is_some() {
                    return Err(malformed(name.at, "dxf_duplicate_entities_section").into());
                }
                let unit = FileUnit::resolve(header.length_unit()?, options.length_unit)?;
                let mut s = GeometrySet {
                    format: DimFormat::AutoCadDxf,
                    unit,
                    entities: Vec::new(),
                    skipped: std::mem::take(&mut before.skipped),
                    notes: std::mem::take(&mut before.notes),
                    metadata: std::mem::take(&mut metadata),
                };
                read_entities(&mut groups, &mut s, budget)?;
                set = Some(s);
            }
            section => {
                let (skipped, notes) = match &mut set {
                    Some(s) => (&mut s.skipped, &mut s.notes),
                    None => (&mut before.skipped, &mut before.notes),
                };
                if section != b"BLOCKS" {
                    *notes.entry("section_not_read").or_insert(0) += 1;
                }
                skip_section(&mut groups, section == b"BLOCKS", skipped, budget)?;
            }
        }
    }
    set.ok_or(malformed(end_of(bytes), "dxf_no_entities_section").into())
}

#[derive(Default)]
struct Tallies {
    skipped: BTreeMap<fid_io_reg::UntrustedText, u64>,
    notes: BTreeMap<&'static str, u64>,
}

#[derive(Default)]
struct Header<'a> {
    units: Option<(i32, Position)>,
    version: Option<&'a [u8]>,
}

impl Header<'_> {
    /// The unit `$INSUNITS` names; `None` if it is missing or says unitless.
    fn length_unit(&self) -> Result<Option<LengthUnit>, DimError> {
        let Some((code, at)) = self.units else { return Ok(None) };
        Ok(Some(match code {
            0 => return Ok(None),
            1 => LengthUnit::In,
            2 => LengthUnit::Ft,
            4 => LengthUnit::Mm,
            5 => LengthUnit::Cm,
            6 => LengthUnit::M,
            9 => LengthUnit::Thou,
            12 => LengthUnit::Nm,
            13 => LengthUnit::Um,
            // Miles, kilometres, microinches, yards, angstroms and so on up to survey miles.
            3..=24 => {
                return Err(DimError::UnsupportedVariant {
                    format: DimFormat::AutoCadDxf,
                    variant: "insunits_without_exact_length_unit",
                })
            }
            _ => return Err(malformed(at, "dxf_bad_insunits").into()),
        }))
    }
}

fn read_header<'a>(groups: &mut Groups<'a>, budget: &mut Budget) -> Result<Header<'a>, IoError> {
    let mut out = Header::default();
    let mut variable: &[u8] = b"";
    loop {
        let g = groups.next_budgeted(budget)?;
        match g.code {
            0 if g.value.trim_ascii() == b"ENDSEC" => return Ok(out),
            0 => return Err(malformed(g.at, "dxf_section_not_ended")),
            9 => variable = g.value.trim_ascii(),
            70 if variable == b"$INSUNITS" => {
                if out.units.is_some() {
                    return Err(malformed(g.at, "dxf_duplicate_insunits"));
                }
                out.units = Some((integer(g)?, g.at));
            }
            1 if variable == b"$ACADVER" => out.version = Some(g.value.trim_ascii()),
            _ => {}
        }
    }
}

fn skip_section(
    groups: &mut Groups<'_>,
    blocks: bool,
    skipped: &mut BTreeMap<fid_io_reg::UntrustedText, u64>,
    budget: &mut Budget,
) -> Result<(), IoError> {
    loop {
        let g = groups.next_budgeted(budget)?;
        if g.code != 0 {
            continue;
        }
        match g.value.trim_ascii() {
            b"ENDSEC" => return Ok(()),
            b"EOF" | b"SECTION" => return Err(malformed(g.at, "dxf_section_not_ended")),
            b"BLOCK" | b"ENDBLK" => {}
            name if blocks => {
                let mut key = [0u8; 64];
                let text = b"BLOCKS/".iter().chain(name);
                let mut n = 0usize;
                for (slot, b) in key.iter_mut().zip(text) {
                    *slot = *b;
                    n += 1;
                }
                tally(skipped, key.get(..n).unwrap_or(&key), budget, g.at)?;
            }
            _ => {}
        }
    }
}

fn integer(g: Group<'_>) -> Result<i32, IoError> {
    std::str::from_utf8(g.value)
        .ok()
        .and_then(|t| t.trim().parse::<i32>().ok())
        .ok_or(malformed(g.at, "dxf_bad_integer"))
}

/// One corner or centre, coordinate by coordinate.
type Coordinates = [Option<f64>; 3];

#[derive(Clone, Copy, Default)]
struct RawVertex {
    x: f64,
    y: Option<f64>,
    bulge: Option<f64>,
}

/// The groups of one entity that any of the read entities uses.
#[derive(Default)]
struct Raw<'a> {
    handle: Option<&'a [u8]>,
    layer: Option<&'a [u8]>,
    paper_space: bool,
    invisible: bool,
    /// Groups 10..13, 20..23, 30..33.
    points: [Coordinates; 4],
    extrusion: Coordinates,
    thickness: Option<f64>,
    elevation: Option<f64>,
    g40: Option<f64>,
    g41: Option<f64>,
    g42: Option<f64>,
    g43: Option<f64>,
    g50: Option<f64>,
    g51: Option<f64>,
    flags: Option<i32>,
    count: Option<i32>,
    has_width: bool,
    vertices: Vec<RawVertex>,
}

fn set_once<T>(slot: &mut Option<T>, value: T, at: Position) -> Result<(), IoError> {
    if slot.is_some() {
        return Err(malformed(at, "dxf_duplicate_group"));
    }
    *slot = Some(value);
    Ok(())
}

/// Reads the groups of one entity up to the next group 0.
fn read_raw<'a>(groups: &mut Groups<'a>, light: bool, budget: &mut Budget) -> Result<Raw<'a>, IoError> {
    let mut raw = Raw::default();
    let mut in_application_group = false;
    loop {
        let g = groups.next_budgeted(budget)?;
        if g.code == 0 {
            groups.put_back(g);
            return Ok(raw);
        }
        if g.code == 102 {
            in_application_group = g.value.trim_ascii().starts_with(b"{");
            continue;
        }
        if in_application_group || g.code >= 1000 {
            continue;
        }
        let real = || number_at(g.value.trim_ascii(), g.at, "dxf_bad_real");
        match g.code {
            5 => raw.handle = Some(g.value.trim_ascii()),
            8 => raw.layer = Some(g.value.trim_ascii()),
            67 => raw.paper_space = integer(g)? != 0,
            60 => raw.invisible = integer(g)? != 0,
            10 if light => {
                budget.charge_elements(1, g.at)?;
                push(&mut raw.vertices, RawVertex { x: real()?, ..RawVertex::default() }, budget, g.at)?;
            }
            20 if light => {
                let v = raw.vertices.last_mut().ok_or(malformed(g.at, "dxf_vertex_without_x"))?;
                set_once(&mut v.y, real()?, g.at)?;
            }
            42 if light => {
                let v = raw.vertices.last_mut().ok_or(malformed(g.at, "dxf_vertex_without_x"))?;
                set_once(&mut v.bulge, real()?, g.at)?;
            }
            40 | 41 if light => raw.has_width |= real()? != 0.0,
            10..=13 | 20..=23 | 30..=33 => {
                let (axis, corner) = (g.code / 10 - 1, g.code % 10);
                let slot = usize::try_from(corner)
                    .ok()
                    .and_then(|c| raw.points.get_mut(c))
                    .and_then(|p| usize::try_from(axis).ok().and_then(|a| p.get_mut(a)))
                    .ok_or(malformed(g.at, "dxf_bad_group_code"))?;
                set_once(slot, real()?, g.at)?;
            }
            210 | 220 | 230 => {
                let axis = usize::try_from((g.code - 210) / 10).unwrap_or(0);
                if let Some(slot) = raw.extrusion.get_mut(axis) {
                    set_once(slot, real()?, g.at)?;
                }
            }
            38 => set_once(&mut raw.elevation, real()?, g.at)?,
            39 => set_once(&mut raw.thickness, real()?, g.at)?,
            40 => set_once(&mut raw.g40, real()?, g.at)?,
            41 => set_once(&mut raw.g41, real()?, g.at)?,
            42 => set_once(&mut raw.g42, real()?, g.at)?,
            43 => set_once(&mut raw.g43, real()?, g.at)?,
            50 => set_once(&mut raw.g50, real()?, g.at)?,
            51 => set_once(&mut raw.g51, real()?, g.at)?,
            70 => set_once(&mut raw.flags, integer(g)?, g.at)?,
            90 => set_once(&mut raw.count, integer(g)?, g.at)?,
            _ => {}
        }
    }
}

/// An object coordinate system: its axes in world coordinates. The origins coincide.
struct Ocs {
    x: [f64; 3],
    y: [f64; 3],
    z: [f64; 3],
}

impl Ocs {
    /// The arbitrary axis algorithm.
    fn new(extrusion: Coordinates, at: Position) -> Result<Self, IoError> {
        let n = match extrusion {
            [None, None, None] => [0.0, 0.0, 1.0],
            [Some(x), Some(y), Some(z)] => [x, y, z],
            _ => return Err(malformed(at, "dxf_incomplete_extrusion")),
        };
        let z = unit(n).ok_or(malformed(at, "dxf_bad_extrusion"))?;
        let [nx, ny, _] = z;
        const LIMIT: f64 = 1.0 / 64.0;
        let helper = if nx.abs() < LIMIT && ny.abs() < LIMIT { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
        let x = unit(cross(helper, z)).ok_or(malformed(at, "dxf_bad_extrusion"))?;
        let y = unit(cross(z, x)).ok_or(malformed(at, "dxf_bad_extrusion"))?;
        Ok(Ocs { x, y, z })
    }

    fn world(&self, p: [f64; 3]) -> [f64; 3] {
        let ([px, py, pz], [ax, ay, az], [bx, by, bz], [cx, cy, cz]) = (p, self.x, self.y, self.z);
        [px * ax + py * bx + pz * cx, px * ay + py * by + pz * cy, px * az + py * bz + pz * cz]
    }
}

fn cross([a, b, c]: [f64; 3], [u, v, w]: [f64; 3]) -> [f64; 3] {
    [b * w - c * v, c * u - a * w, a * v - b * u]
}

fn unit([a, b, c]: [f64; 3]) -> Option<[f64; 3]> {
    let len = (a * a + b * b + c * c).sqrt();
    (len.is_finite() && len > 0.0).then_some([a / len, b / len, c / len])
}

/// An open `POLYLINE` that waits for its vertices.
struct OpenPolyline<'a> {
    raw: Raw<'a>,
    at: Position,
    vertices: Vec<PolylineVertex>,
    /// Set if the polyline is counted instead of read.
    skip: Option<&'static str>,
}

fn read_entities<'a>(groups: &mut Groups<'a>, set: &mut GeometrySet, budget: &mut Budget) -> Result<(), IoError> {
    let mut open: Option<OpenPolyline<'a>> = None;
    loop {
        let g = groups.next_budgeted(budget)?;
        if g.code != 0 {
            return Err(malformed(g.at, "dxf_expected_entity"));
        }
        let name = g.value.trim_ascii();
        if name == b"VERTEX" {
            if let Some(poly) = &mut open {
                budget.charge_elements(1, g.at)?;
                let raw = read_raw(groups, false, budget)?;
                polyline_vertex(poly, &raw, set, budget, g.at)?;
                continue;
            }
        }
        if name == b"SEQEND" {
            if let Some(poly) = open.take() {
                read_raw(groups, false, budget)?;
                close_polyline(poly, set, budget)?;
                continue;
            }
        }
        if open.is_some() {
            return Err(malformed(g.at, "dxf_polyline_not_ended"));
        }
        match name {
            b"ENDSEC" => return Ok(()),
            b"EOF" | b"SECTION" => return Err(malformed(g.at, "dxf_section_not_ended")),
            _ => {}
        }
        budget.charge_elements(1, g.at)?;
        let known = matches!(name, b"POINT" | b"LINE" | b"CIRCLE" | b"ARC" | b"3DFACE" | b"LWPOLYLINE" | b"POLYLINE");
        if !known {
            tally(&mut set.skipped, name, budget, g.at)?;
            loop {
                let next = groups.next_budgeted(budget)?;
                if next.code == 0 {
                    groups.put_back(next);
                    break;
                }
            }
            continue;
        }
        let raw = read_raw(groups, name == b"LWPOLYLINE", budget)?;
        let elevated = name != b"LWPOLYLINE" && raw.elevation.is_some_and(|z| z != 0.0);
        let hidden = if raw.paper_space {
            Some("paper_space_entity")
        } else if raw.invisible {
            Some("invisible_entity")
        } else if elevated {
            Some(ELEVATED)
        } else {
            None
        };
        if name == b"POLYLINE" {
            // Bits 2 and 4: fitted curves and splines; 16 and 64: meshes.
            let flags = raw.flags.unwrap_or(0);
            let skip = hidden.or(if flags & (16 | 64) != 0 {
                Some("polyline_mesh")
            } else if flags & (2 | 4) != 0 {
                Some("polyline_with_fitted_curve")
            } else {
                None
            });
            open = Some(OpenPolyline { raw, at: g.at, vertices: Vec::new(), skip });
            continue;
        }
        if let Some(why) = hidden {
            tally(&mut set.skipped, name, budget, g.at)?;
            set.note(why);
            continue;
        }
        let shape = shape_of(name, &raw, set, budget, g.at)?;
        emit(&raw, shape, set, budget, g.at)?;
    }
}

fn emit(
    raw: &Raw<'_>,
    shape: GeomShape,
    set: &mut GeometrySet,
    budget: &mut Budget,
    at: Position,
) -> Result<(), IoError> {
    let text = |v: Option<&[u8]>, budget: &mut Budget| v.map(|v| untrusted(v, budget, at)).transpose();
    let entity = GeomEntity { name: text(raw.handle, budget)?, group: text(raw.layer, budget)?, shape };
    if raw.thickness.is_some_and(|t| t != 0.0) {
        set.note("thickness_not_carried");
    }
    push(&mut set.entities, entity, budget, at)
}

/// X and Y must be there; a Z that is not written is 0 and noted.
fn located([x, y, z]: Coordinates, set: &mut GeometrySet, at: Position) -> Result<[f64; 3], IoError> {
    let missing = malformed(at, "dxf_missing_coordinate");
    let (x, y) = (x.ok_or(missing.clone())?, y.ok_or(missing)?);
    let z = z.unwrap_or_else(|| {
        set.note("z_not_written_read_as_0");
        0.0
    });
    Ok([x, y, z])
}

fn shape_of(
    name: &[u8],
    raw: &Raw<'_>,
    set: &mut GeometrySet,
    budget: &mut Budget,
    at: Position,
) -> Result<GeomShape, IoError> {
    let file_unit = set.unit;
    let [p0, p1, p2, p3] = raw.points;
    Ok(match name {
        b"POINT" => GeomShape::Point(file_unit.metres3(located(p0, set, at)?, at)?),
        b"LINE" => GeomShape::Segment {
            start_m: file_unit.metres3(located(p0, set, at)?, at)?,
            end_m: file_unit.metres3(located(p1, set, at)?, at)?,
        },
        b"3DFACE" => {
            let mut corners_m = [[0.0; 3]; 4];
            for (slot, p) in corners_m.iter_mut().zip([p0, p1, p2, p3]) {
                *slot = file_unit.metres3(located(p, set, at)?, at)?;
            }
            let invisible_edges = u8::try_from(raw.flags.unwrap_or(0))
                .ok()
                .filter(|f| *f < 16)
                .ok_or(malformed(at, "dxf_bad_edge_flags"))?;
            GeomShape::Face { corners_m, invisible_edges }
        }
        b"LWPOLYLINE" => {
            let declared = raw.count.and_then(|n| usize::try_from(n).ok());
            if declared != Some(raw.vertices.len()) {
                return Err(malformed(at, "dxf_vertex_count_mismatch"));
            }
            let ocs = Ocs::new(raw.extrusion, at)?;
            let z = raw.elevation.unwrap_or(0.0);
            let mut vertices = Vec::new();
            for v in &raw.vertices {
                let y = v.y.ok_or(malformed(at, "dxf_missing_coordinate"))?;
                let point_m = file_unit.metres3(ocs.world([v.x, y, z]), at)?;
                push(&mut vertices, PolylineVertex { point_m, bulge: v.bulge.unwrap_or(0.0) }, budget, at)?;
            }
            if raw.has_width || raw.g43.is_some_and(|w| w != 0.0) {
                set.note("width_not_carried");
            }
            GeomShape::Polyline { vertices, closed: raw.flags.unwrap_or(0) & 1 != 0, normal: Some(ocs.z) }
        }
        _ => {
            let ocs = Ocs::new(raw.extrusion, at)?;
            let center_m = file_unit.metres3(ocs.world(located(p0, set, at)?), at)?;
            let radius = raw.g40.filter(|r| *r > 0.0).ok_or(malformed(at, "dxf_bad_radius"))?;
            let radius_m = file_unit.metres(radius, at)?;
            if name == b"CIRCLE" {
                GeomShape::Circle { center_m, radius_m, normal: ocs.z }
            } else {
                let angle = |v: Option<f64>| v.map(f64::to_radians).ok_or(malformed(at, "dxf_missing_angle"));
                GeomShape::Arc {
                    center_m,
                    radius_m,
                    x_axis: ocs.x,
                    y_axis: ocs.y,
                    start_rad: angle(raw.g50)?,
                    end_rad: angle(raw.g51)?,
                }
            }
        }
    })
}

fn polyline_vertex(
    poly: &mut OpenPolyline<'_>,
    raw: &Raw<'_>,
    set: &mut GeometrySet,
    budget: &mut Budget,
    at: Position,
) -> Result<(), IoError> {
    if poly.skip.is_some() {
        return Ok(());
    }
    if raw.elevation.is_some_and(|z| z != 0.0) {
        poly.skip = Some(ELEVATED);
        return Ok(());
    }
    let [p, ..] = raw.points;
    let [x, y, z] = p;
    let in_space = poly.raw.flags.unwrap_or(0) & 8 != 0;
    let point = if in_space {
        located(p, set, at)?
    } else {
        // The elevation of a plane polyline is group 30 of the POLYLINE itself.
        let [[.., elevation], ..] = poly.raw.points;
        let elevation = elevation.unwrap_or(0.0);
        if z.is_some_and(|z| z != elevation) {
            poly.skip = Some("vertex_off_polyline_elevation");
            return Ok(());
        }
        located([x, y, Some(elevation)], set, at)?
    };
    let bulge = raw.g42.unwrap_or(0.0);
    if in_space && bulge != 0.0 {
        return Err(malformed(at, "dxf_bulge_in_3d_polyline"));
    }
    if [raw.g40, raw.g41].iter().any(|w| w.is_some_and(|w| w != 0.0)) {
        poly.raw.has_width = true;
    }
    push(&mut poly.vertices, PolylineVertex { point_m: point, bulge }, budget, at)
}

fn close_polyline(poly: OpenPolyline<'_>, set: &mut GeometrySet, budget: &mut Budget) -> Result<(), IoError> {
    let OpenPolyline { raw, at, mut vertices, skip } = poly;
    if let Some(why) = skip {
        tally(&mut set.skipped, b"POLYLINE", budget, at)?;
        set.note(why);
        return Ok(());
    }
    let flags = raw.flags.unwrap_or(0);
    let ocs = if flags & 8 == 0 { Some(Ocs::new(raw.extrusion, at)?) } else { None };
    for v in &mut vertices {
        let world = ocs.as_ref().map_or(v.point_m, |o| o.world(v.point_m));
        v.point_m = set.unit.metres3(world, at)?;
    }
    if raw.has_width || [raw.g40, raw.g41].iter().any(|w| w.is_some_and(|w| w != 0.0)) {
        set.note("width_not_carried");
    }
    let shape = GeomShape::Polyline { vertices, closed: flags & 1 != 0, normal: ocs.map(|o| o.z) };
    emit(&raw, shape, set, budget, at)
}
