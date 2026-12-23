//! OPC relationship and core mesh decoding. Frames follow the row-vector convention
//! in the 3MF data. Vertices stay in object coordinates (SI), even for repeated items.
use super::*;
use crate::{BuiltMesh, MeshBuilder, SourcePrecision};
use fid_geo_types::FrameRef;
use fid_xml::{Element, EventKind, XmlReader};
use std::sync::Arc;
const CORE: &str = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
const OPC: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const AGAIN: &str = "Export the file again";
const REL: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";

/// The meshes that a file places may take this much for each byte of the file and of what it unpacks to, and
/// [`PLACED_BY_ANY_FILE`]. A vertex and a triangle take 24 bytes each and have about 30 in XML. So a scan of
/// any size passes, while a small file that places one mesh again and again does not grow without end.
const PLACED_PER_BYTE: u64 = 2;
const PLACED_BY_ANY_FILE: u64 = 256 << 20;

pub type Transform = [f64; 12];
pub const IDENTITY: Transform = [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.];
#[derive(Clone, Debug)]
pub struct Item {
    pub object: u32,
    /// The name of the object, or of the nearest one that holds it. Untrusted, empty when none has one.
    pub name: Arc<str>,
    pub geometry: Arc<BuiltMesh>,
    /// Build transform and outward-to-inward component transforms, translations in m.
    pub frames: Vec<Transform>,
}
impl Item {
    /// The mesh where its build transform and components put it. A frame that mirrors also turns the
    /// triangles, so that they still face out of the part.
    pub fn placed(&self) -> TmfResult<fid_geo_types::Mesh> {
        let local = &self.geometry.mesh;
        let mut points = Vec::new();
        points.try_reserve_exact(local.vertex_count() as usize).map_err(|_| "allocation_failed")?;
        for v in 0..local.vertex_count() {
            let mut p = local.vertex(v).ok_or("malformed")?;
            for m in self.frames.iter().rev() {
                // Rows of the matrix, and the translation in the last one.
                p = std::array::from_fn(|k| (p[0] * m[k] + p[1] * m[3 + k]) + p[2] * m[6 + k] + m[9 + k]);
            }
            points.push(p);
        }
        let mirrors = |m: &Transform| {
            let [a, b, c, d, e, f, g, h, i, ..] = *m;
            (a * (e * i - f * h) - b * (d * i - f * g)) + c * (d * h - e * g) < 0.
        };
        let turned = self.frames.iter().filter(|m| mirrors(m)).count() % 2 == 1;
        let triangles: Vec<[u64; 3]> =
            local.triangles().map(|[a, b, c]| if turned { [a, c, b] } else { [a, b, c] }).collect();
        fid_geo_types::Mesh::from_points(local.frame(), &points, &triangles).map_err(|_| "malformed".into())
    }
}
#[derive(Clone, Debug)]
pub struct Model {
    pub declared: LengthUnit,
    pub unit: LengthUnit,
    /// Whether the file names its unit. Without a name it is the millimetre.
    pub unit_given: bool,
    pub items: Vec<Item>,
    /// Foreign optional elements and attributes skipped by this core reader.
    pub ignored_extensions: u64,
}
/// Most placed meshes of one package, and most frames on the way to all of them.
const MAX_ITEMS: usize = 100_000;
const MAX_FRAMES: usize = 1_000_000;

struct Component {
    object: u32,
    frame: Transform,
}
#[derive(Default)]
struct Object {
    name: Arc<str>,
    mesh: Option<Arc<BuiltMesh>>,
    parts: Vec<Component>,
}

fn build_error(error: crate::MeshBuildError) -> Error {
    match error {
        crate::MeshBuildError::Io(e) => e.into(),
        crate::MeshBuildError::AllocationFailed { .. } => Error::limit("alloc"),
        crate::MeshBuildError::MalformedFace { face, vertex_index, vertex_count } => fault(format!(
            "triangle {} of an object names the point {vertex_index}, and the object has {vertex_count} points, \
             counted from 0. {AGAIN}",
            face.saturating_add(1)
        )),
        e => e.code().into(),
    }
}
fn xml(
    data: &[u8],
    budget: &mut Budget,
    mut visit: impl FnMut(EventKind, Position, &mut Budget) -> TmfResult<()>,
) -> TmfResult<()> {
    // The XML pull reader owns its Budget. Mirror the outer limits, then
    // transfer its measured charges back before returning.
    let limits = budget.limits();
    let request = LimitRequest::default()
        .alloc(limits.alloc().saturating_sub(budget.alloc_used()))
        .elements(limits.elements().saturating_sub(budget.elements_used()))
        .depth(limits.depth())
        .bytes(limits.bytes());
    let mut xml = XmlReader::new(BoundedSource::new(data, Budget::new(Principal::Script, &request)?));
    while let Some(event) = xml.next_event().map_err(|e| match e {
        fid_xml::XmlError::LimitExceeded { limit, .. } => Error::limit(limit.as_str()),
        fid_xml::XmlError::Harness(io) => io.into(),
        e => Error::from(e.code()),
    })? {
        visit(event.kind, event.pos, budget)?;
    }
    budget.charge_alloc(xml.budget().alloc_used(), Position::byte(0))?;
    budget.charge_elements(xml.budget().elements_used(), Position::byte(0))?;
    Ok(())
}
fn attr<'a>(e: &'a Element, key: &str) -> Option<&'a str> {
    e.attrs.iter().find(|a| a.name.ns.is_none() && a.name.local == key).map(|a| a.value.raw())
}
fn req<'a>(e: &'a Element, key: &str) -> TmfResult<&'a str> {
    attr(e, key).ok_or_else(|| "malformed".into())
}
fn index(e: &Element, key: &str) -> TmfResult<u32> {
    req(e, key)?.parse::<u32>().map_err(|_| "malformed".into())
}
fn object_id(e: &Element, key: &str) -> TmfResult<u32> {
    let value = index(e, key)?;
    if value == 0 {
        return Err("malformed".into());
    }
    Ok(value)
}
fn number(text: &str) -> TmfResult<f64> {
    text.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| {
        let text: String = text.chars().take(40).collect();
        fault(format!("\"{text}\" stands where a number should be. {AGAIN}"))
    })
}
fn component(e: &Element, unit: LengthUnit) -> TmfResult<Component> {
    let mut frame = IDENTITY;
    if let Some(text) = attr(e, "transform") {
        let mut values = text.split_ascii_whitespace();
        for (i, x) in frame.iter_mut().enumerate() {
            *x = number(values.next().ok_or("malformed")?)?;
            if i >= 9 {
                *x = to_metres(*x, unit).map_err(|_| "malformed")?;
            }
        }
        if values.next().is_some() {
            return Err("malformed".into());
        }
    }
    Ok(Component { object: object_id(e, "objectid")?, frame })
}
fn model_path(data: &[u8], budget: &mut Budget) -> TmfResult<String> {
    let mut path = None;
    let mut depth = 0;
    xml(data, budget, |event, _, _| {
        match event {
            EventKind::Start(e) => {
                if e.name.ns.as_deref() != Some(OPC) {
                    return Err("malformed".into());
                }
                match (depth, e.name.local.as_str()) {
                    (0, "Relationships") => {}
                    (1, "Relationship") => {
                        if req(&e, "Type")? == REL {
                            if path.is_some() || attr(&e, "TargetMode").is_some_and(|s| s != "Internal") {
                                return Err("malformed".into());
                            }
                            let target = req(&e, "Target")?;
                            let file = target.strip_prefix('/').unwrap_or(target);
                            if file.len() > 1024
                                || file.contains([':', '\\', '#', '?'])
                                || file.split('/').any(|x| matches!(x, "" | "." | ".."))
                            {
                                return Err("malformed".into());
                            }
                            path = Some(file.to_string());
                        }
                    }
                    _ => return Err("malformed".into()),
                }
                depth += 1;
            }
            EventKind::End { .. } => depth -= 1,
            _ => {}
        }
        Ok(())
    })?;
    path.ok_or_else(|| "malformed".into())
}
pub(super) fn read(data: &[u8], caller: Option<LengthUnit>, replace: bool, budget: &mut Budget) -> TmfResult<Model> {
    let archive = package::Package::open(data, budget)?;
    let size = archive.unpacked.saturating_add(data.len() as u64);
    let most = size.saturating_mul(PLACED_PER_BYTE).saturating_add(PLACED_BY_ANY_FILE);
    let name = model_path(&archive.part("_rels/.rels", budget)?, budget)?;
    let bytes = archive.part(&name, budget)?;
    let mut declared = LengthUnit::Mm;
    let mut unit = declared;
    let mut unit_given = false;
    let mut stack = Vec::<String>::new();
    let mut objects = BTreeMap::<u32, Object>::new();
    let mut current = 0;
    let mut builder = None;
    let mut build = Vec::new();
    let mut resources = false;
    let mut built = false;
    let mut ignored_extensions = 0_u64;
    let mut omitted_depth = 0_u32;
    xml(&bytes, budget, |event, at, budget| {
        // Never treat a core-named descendant of an optional extension as
        // an actual build item. XML limits still cover the ignored subtree.
        if omitted_depth > 0 {
            match event {
                EventKind::Start(_) => omitted_depth += 1,
                EventKind::End { .. } => omitted_depth -= 1,
                _ => {}
            }
            return Ok(());
        }
        match event {
            EventKind::Start(e) => {
                if e.name.ns.as_deref() != Some(CORE) {
                    if stack.is_empty() || e.name.ns.is_none() {
                        return Err("unsupported_extension".into());
                    }
                    ignored_extensions += 1;
                    omitted_depth = 1;
                    return Ok(());
                }
                ignored_extensions += e
                    .attrs
                    .iter()
                    .filter(|a| {
                        a.name
                            .ns
                            .as_deref()
                            .is_some_and(|uri| uri != CORE && uri != "http://www.w3.org/XML/1998/namespace")
                    })
                    .count() as u64;
                match (stack.last().map_or("", String::as_str), e.name.local.as_str()) {
                    ("", "model") => {
                        if attr(&e, "requiredextensions").is_some_and(|s| !s.is_empty()) {
                            return Err("unsupported_extension".into());
                        }
                        let given = attr(&e, "unit");
                        unit_given = given.is_some();
                        declared = to_unit(given.unwrap_or("millimeter"))?;
                        unit = resolve_unit(Some(declared), caller, replace)
                            .map_err(|e| Error {
                                text: caller.map(|given| fid_io_reg::env::import::unit_differs(declared, given)),
                                ..e.into()
                            })?
                            .unit();
                    }
                    ("model", "resources") if !resources && !built => resources = true,
                    ("model", "build") if resources && !built => built = true,
                    ("resources", "object") => {
                        current = object_id(&e, "id")?;
                        let name = attr(&e, "name").unwrap_or_default().trim();
                        budget.charge_alloc(256 + name.len() as u64, at)?;
                        let object = Object { name: name.into(), ..Object::default() };
                        if objects.insert(current, object).is_some() {
                            return Err("malformed".into());
                        }
                    }
                    ("object", "mesh") => {
                        let obj = objects.get(&current).ok_or("malformed")?;
                        if obj.mesh.is_some() || !obj.parts.is_empty() {
                            return Err("malformed".into());
                        }
                        builder = Some(MeshBuilder::new(SourcePrecision::F64));
                    }
                    ("mesh", "vertices" | "triangles") | ("model", "metadata") | ("object", "components") => {}
                    ("vertices", "vertex") => {
                        let x = |key| -> TmfResult<f64> {
                            to_metres(number(req(&e, key)?)?, unit).map_err(|_| "malformed".into())
                        };
                        builder
                            .as_mut()
                            .ok_or("malformed")?
                            .push_vertex([x("x")?, x("y")?, x("z")?], budget, at)
                            .map_err(build_error)?;
                    }
                    ("triangles", "triangle") => {
                        builder
                            .as_mut()
                            .ok_or("malformed")?
                            .push_face([index(&e, "v1")?, index(&e, "v2")?, index(&e, "v3")?], budget, at)
                            .map_err(build_error)?;
                    }
                    ("components", "component") => {
                        budget.charge_alloc(128, at)?;
                        let obj = objects.get_mut(&current).ok_or("malformed")?;
                        if obj.mesh.is_some() {
                            return Err("malformed".into());
                        }
                        obj.parts.push(component(&e, unit)?);
                    }
                    ("build", "item") => {
                        budget.charge_alloc(128, at)?;
                        build.push(component(&e, unit)?);
                    }
                    _ => return Err("malformed".into()),
                }
                stack.push(e.name.local);
            }
            EventKind::End { name, .. } => {
                if name.local == "mesh" {
                    let mesh = builder
                        .take()
                        .ok_or("malformed")?
                        .build_mesh(FrameRef::from_bytes([0; 16]), budget, at)
                        .map_err(build_error)?;
                    if mesh.counts.faces == 0 {
                        return Err(fault("an object has no triangle. Take it out, then export the file again"));
                    }
                    objects.get_mut(&current).ok_or("malformed")?.mesh = Some(Arc::new(mesh));
                }
                if stack.pop() != Some(name.local) {
                    return Err("malformed".into());
                }
            }
            EventKind::Text(t) | EventKind::CData(t)
                if !t.raw().trim().is_empty() && !stack.last().is_some_and(|k| k == "metadata") =>
            {
                return Err("malformed".into())
            }
            _ => {}
        }
        Ok(())
    })?;
    if build.is_empty() {
        return Err(fault("the file places no object. Put the part on the build plate, then export it again"));
    }
    let mut items: Vec<Item> = Vec::new();
    let (mut placed, mut geometry) = (0, 0u64);
    for root in &build {
        let mut pending = vec![(root, vec![], BTreeSet::new(), Arc::<str>::from(""))];
        while let Some((link, mut frames, mut visited, mut name)) = pending.pop() {
            if frames.len() >= 64 {
                return Err(Error::limit("depth"));
            }
            if !visited.insert(link.object) {
                return Err(fault(format!("the object {} contains itself. Export the file again", link.object)));
            }
            let missing = || fault(format!("the file places the object {}, which is not in it. {AGAIN}", link.object));
            let obj = objects.get(&link.object).ok_or_else(missing)?;
            budget.charge_elements(1, Position::byte(0))?;
            frames.push(link.frame);
            if !obj.name.is_empty() {
                name = Arc::clone(&obj.name);
            }
            if let Some(mesh) = &obj.mesh {
                // A few objects that hold each other several times stand for any number of items.
                placed += frames.len();
                if items.len() >= MAX_ITEMS || placed > MAX_FRAMES {
                    return Err(Error::limit("elements"));
                }
                geometry = geometry.saturating_add((mesh.counts.vertices + mesh.counts.faces).saturating_mul(24));
                if geometry > most {
                    return Err(Error::limit("alloc"));
                }
                budget.charge_alloc(160 + frames.len() as u64 * 96, Position::byte(0))?;
                items.push(Item { object: link.object, name, geometry: Arc::clone(mesh), frames });
            } else {
                if obj.parts.is_empty() {
                    return Err("malformed".into());
                }
                budget.charge_alloc((256 + frames.len() as u64 * 192) * obj.parts.len() as u64, Position::byte(0))?;
                for part in obj.parts.iter().rev() {
                    pending.push((part, frames.clone(), visited.clone(), Arc::clone(&name)));
                }
            }
        }
    }
    Ok(Model { declared, unit, unit_given, items, ignored_extensions })
}

fn external(x: f64, unit: LengthUnit) -> TmfResult<f64> {
    let (p, q) = unit.ratio();
    let v = x / (f64::from(p) / f64::from(q));
    if v.is_finite() {
        Ok(v)
    } else {
        Err("malformed".into())
    }
}
fn transform(frame: &Transform, unit: LengthUnit) -> TmfResult<String> {
    let mut fields = Vec::new();
    for (i, x) in frame.iter().enumerate() {
        if !x.is_finite() {
            return Err("malformed".into());
        }
        fields.push(if i >= 9 { external(*x, unit)? } else { *x }.to_string());
    }
    Ok(fields.join(" "))
}
pub(super) fn write(items: &[Item], unit: LengthUnit) -> TmfResult<Vec<u8>> {
    use std::fmt::Write;
    if items.is_empty() {
        return Err("no_meshes".into());
    }
    let mut model = format!(r#"<model xmlns="{CORE}" unit="{}"><resources>"#, unit_name(unit)?);
    let mut build = String::from("<build>");
    let mut id = 0u64;
    for item in items {
        id += 1;
        let mesh = &item.geometry.mesh;
        write!(model, r#"<object id="{id}" type="model"><mesh><vertices>"#).map_err(|_| "encode")?;
        for i in 0..mesh.vertex_count() {
            let [x, y, z] = mesh.vertex(i).ok_or("malformed")?;
            write!(
                model,
                r#"<vertex x="{}" y="{}" z="{}"/>"#,
                external(x, unit)?,
                external(y, unit)?,
                external(z, unit)?
            )
            .map_err(|_| "encode")?;
        }
        model.push_str("</vertices><triangles>");
        for [a, b, c] in mesh.triangles() {
            write!(model, r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#).map_err(|_| "encode")?;
        }
        model.push_str("</triangles></mesh></object>");
        let (outer, inner) = item.frames.split_first().ok_or("missing_frame")?;
        for frame in inner.iter().rev() {
            let child = id;
            id += 1;
            write!(model,r#"<object id="{id}" type="model"><components><component objectid="{child}" transform="{}"/></components></object>"#,transform(frame,unit)?).map_err(|_|"encode")?;
        }
        write!(build, r#"<item objectid="{id}" transform="{}"/>"#, transform(outer, unit)?).map_err(|_| "encode")?;
    }
    model.push_str("</resources>");
    model.push_str(&build);
    model.push_str("</build></model>");
    let rels = format!(
        r#"<Relationships xmlns="{OPC}"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="{REL}"/></Relationships>"#
    );
    let types=br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>"#;
    package::write(&[
        ("[Content_Types].xml", types),
        ("_rels/.rels", rels.as_bytes()),
        ("3D/3dmodel.model", model.as_bytes()),
    ])
}
