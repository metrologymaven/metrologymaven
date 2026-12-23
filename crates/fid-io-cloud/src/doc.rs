//! The payload of an imported cloud: a short JSON document that names the chunk manifest of its
//! points (`GEO.OOC.LAYOUT`) and holds what the file says about them as a whole. The points are in
//! metres, in the coordinates of the file, and are never moved by a pose that the file gives.

use crate::stream::{layout_error, PointSink, ScanKey};
use fid_canon::CValue;
use fid_geo_ooc::{ChunkStore, OocError};
use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_io_reg::env::import::{Counted, ElementSize, StageSink};
use fid_io_reg::report::ReportBuilder;
use fid_io_reg::{IoError, Position, UntrustedText};
use fid_types::Digest;
use std::cell::RefCell;
use std::collections::BTreeMap;

/// The element type of an imported cloud.
pub const ELEMENT_TYPE: &str = "geo.point_set";
const VERSION: &str = "fid-cloud@1";
/// Largest payload document, in bytes.
pub const MAX_DOC_BYTES: u64 = 64 << 10;
/// Largest list of labels, in bytes.
pub const MAX_LABEL_BYTES: u64 = 1 << 30;
/// The world frame.
pub const WORLD: FrameRef = FrameRef::from_bytes([0; 16]);

/// What the points of a table are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Nominal,
    Actual,
}
impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Nominal => "nominal",
            Role::Actual => "actual",
        }
    }
    pub fn from_wire(s: &str) -> Option<Role> {
        [Role::Nominal, Role::Actual].into_iter().find(|r| r.as_str() == s)
    }
}

/// Bytes in the chunk store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobRef {
    pub address: Digest,
    pub bytes: u64,
}

/// The place of a scan in the coordinates of its file: rows of the rotation, then the translation in
/// metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub r: [[f64; 3]; 3],
    pub t: [f64; 3],
}
impl Pose {
    fn turn(&self, v: [f64; 3]) -> [f64; 3] {
        self.r.map(|[a, b, c]| a * v[0] + b * v[1] + c * v[2])
    }
    fn place(&self, p: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = self.turn(p);
        [x + self.t[0], y + self.t[1], z + self.t[2]]
    }
}

/// How the coordinates of one axis were rounded in the file, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisRounding {
    pub scale: f64,
    pub offset: f64,
    /// Standard uncertainty of the rounding.
    pub u: f64,
}

/// What a file says about a cloud besides its points.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CloudMeta {
    pub role: Option<Role>,
    pub pose: Option<Pose>,
    pub rounding: Option<[AxisRounding; 3]>,
    /// The type of each stored coordinate, such as `f64` or `scaled 0.001`.
    pub precision: Option<[String; 3]>,
    /// The coordinate system the file held the points in, when it was not Cartesian.
    pub converted_from: Option<String>,
}

/// The payload of an imported cloud.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudDoc {
    pub points: BlobRef,
    /// One name per point, in the order of the points: untrusted text.
    pub labels: Option<BlobRef>,
    pub meta: CloudMeta,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}
fn obj<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
/// `0.0` for either zero: JSON has one.
fn num(x: f64) -> CValue {
    CValue::Num(x + 0.0)
}
fn get<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    let CValue::Obj(fields) = v else { return None };
    fields.get(key)
}
fn string(v: Option<&CValue>) -> Option<&str> {
    match v? {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}
fn numbers<const N: usize>(v: Option<&CValue>) -> Option<[f64; N]> {
    let CValue::Arr(items) = v? else { return None };
    let list = items.iter().map(|v| if let CValue::Num(n) = v { Some(*n) } else { None });
    list.collect::<Option<Vec<f64>>>()?.try_into().ok()
}

impl BlobRef {
    fn to_value(self) -> CValue {
        obj([("address", text(self.address.as_str())), ("bytes", text(&self.bytes.to_string()))])
    }
    fn from_value(v: &CValue) -> Option<BlobRef> {
        let address = Digest::parse(string(get(v, "address"))?).ok()?;
        Some(BlobRef { address, bytes: string(get(v, "bytes"))?.parse().ok()? })
    }
}

impl CloudDoc {
    /// Whether `payload` is a cloud document.
    pub fn is(payload: &[u8]) -> bool {
        payload.first() == Some(&b'{')
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, IoError> {
        let mut o: BTreeMap<String, CValue> = BTreeMap::new();
        let mut add = |k: &str, v: Option<CValue>| {
            if let Some(v) = v {
                o.insert(k.to_string(), v);
            }
        };
        let m = &self.meta;
        add("format", Some(text(VERSION)));
        add("points", Some(self.points.to_value()));
        add("labels", self.labels.map(BlobRef::to_value));
        add("role", m.role.map(|r| text(r.as_str())));
        add("converted_from", m.converted_from.as_deref().map(text));
        add("precision", m.precision.as_ref().map(|p| CValue::Arr(p.iter().map(|s| text(s)).collect())));
        add("pose", m.pose.map(|p| CValue::Arr(p.r.into_iter().flatten().chain(p.t).map(num).collect())));
        let axis = |a: AxisRounding| CValue::Arr(vec![num(a.scale), num(a.offset), num(a.u)]);
        add("rounding", m.rounding.map(|axes| CValue::Arr(axes.map(axis).to_vec())));
        fid_canon::to_canonical_bytes(&CValue::Obj(o))
            .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "cloud_metadata" })
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<CloudDoc> {
        let v = fid_canon::parse_with_limits(bytes, usize::try_from(MAX_DOC_BYTES).ok()?, 8).ok()?;
        if string(get(&v, "format")) != Some(VERSION) {
            return None;
        }
        // A field that is there must read back.
        fn read<T>(v: &CValue, key: &str, f: impl Fn(&CValue) -> Option<T>) -> Option<Option<T>> {
            get(v, key).map_or(Some(None), |x| f(x).map(Some))
        }
        let word = |v: &CValue| string(Some(v)).map(str::to_string);
        let three = |v: &CValue| -> Option<[String; 3]> {
            let CValue::Arr(items) = v else { return None };
            items.iter().map(word).collect::<Option<Vec<_>>>()?.try_into().ok()
        };
        let pose = |v: &CValue| -> Option<Pose> {
            let [a, b, c, d, e, f, g, h, i, x, y, z] = numbers(Some(v))?;
            Some(Pose { r: [[a, b, c], [d, e, f], [g, h, i]], t: [x, y, z] })
        };
        let rounding = |v: &CValue| -> Option<[AxisRounding; 3]> {
            let CValue::Arr(axes) = v else { return None };
            let axis = |v| numbers(Some(v)).map(|[scale, offset, u]| AxisRounding { scale, offset, u });
            axes.iter().map(axis).collect::<Option<Vec<_>>>()?.try_into().ok()
        };
        Some(CloudDoc {
            points: BlobRef::from_value(get(&v, "points")?)?,
            labels: read(&v, "labels", BlobRef::from_value)?,
            meta: CloudMeta {
                role: read(&v, "role", |r| Role::from_wire(string(Some(r))?))?,
                pose: read(&v, "pose", pose)?,
                rounding: read(&v, "rounding", rounding)?,
                precision: read(&v, "precision", three)?,
                converted_from: read(&v, "converted_from", word)?,
            },
        })
    }
}

fn store_error(e: OocError) -> IoError {
    layout_error(e, Position::byte(0))
}

/// Memory that is enough to load any cloud that an import takes: the largest scan of
/// [`SinkConfig`](crate::stream::SinkConfig) and what is needed beside its points.
pub const LOAD_BYTES: u64 = (2 << 30) + (1 << 28);

/// The points of an imported cloud as the file holds them, in metres; every chunk is checked.
pub fn points(doc: &CloudDoc, store: &dyn ChunkStore, memory: u64) -> Result<PointCloud, OocError> {
    let manifest = fid_geo_ooc::get_manifest(store, &doc.points.address.to_bytes(), doc.points.bytes)?;
    fid_geo_ooc::to_memory(&manifest, store, memory)
}

/// The names of the points, in the order of the points.
pub fn labels(doc: &CloudDoc, store: &dyn ChunkStore) -> Result<Option<Vec<String>>, OocError> {
    let Some(found) = doc.labels else { return Ok(None) };
    let corrupt = || OocError::Store { code: "integrity", detail: "point labels".into() };
    if found.bytes > MAX_LABEL_BYTES {
        return Err(corrupt());
    }
    let bytes = store.get_blob(&found.address.to_bytes(), found.bytes)?;
    let parsed = fid_canon::parse_with_limits(&bytes, bytes.len(), 2).map_err(|_| corrupt())?;
    let CValue::Arr(items) = parsed else { return Err(corrupt()) };
    let name = |v| if let CValue::Str(s) = v { Ok(s) } else { Err(corrupt()) };
    items.into_iter().map(name).collect::<Result<_, _>>().map(Some)
}

/// `cloud` in the coordinates of its file, so that the scans of one file fit together: moved by the
/// pose of its scan, in the world frame. A cloud without a pose is as it was.
pub fn placed(doc: &CloudDoc, cloud: PointCloud) -> Result<PointCloud, OocError> {
    let Some(pose) = doc.meta.pose else { return Ok(cloud) };
    let (_, buffer, attrs) = cloud.into_parts();
    let moved = |[x, y, z]: [&[f64]; 3], f: &dyn Fn([f64; 3]) -> [f64; 3]| {
        let mut out: [Vec<f64>; 3] = Default::default();
        for ((x, y), z) in x.iter().zip(y).zip(z) {
            out.iter_mut().zip(f([*x, *y, *z])).for_each(|(c, v)| c.push(v));
        }
        out
    };
    let [x, y, z] = moved([&buffer.x, &buffer.y, &buffer.z], &|p| pose.place(p));
    let normal = attrs.normal.as_ref().map(|[x, y, z]| moved([x, y, z], &|n| unit(pose.turn(n)).unwrap_or(n)));
    let attrs = AttributeSet { normal, ..attrs };
    Ok(PointCloud::new(WORLD, PointBuffer::new(x, y, z), attrs)?)
}

/// `v` with length one, or `None` for a vector without a direction.
pub(crate) fn unit(v: [f64; 3]) -> Option<[f64; 3]> {
    let n = fid_num::red::norm2(&v).ok().filter(|n| *n > 0.0 && n.is_finite())?;
    Some(v.map(|x| x / n))
}

/// The parts of the entity being staged, as a chunk store that only takes.
struct Parts<'a, 's, 'b>(RefCell<&'a mut StageSink<'s, 'b>>, RefCell<Option<IoError>>);
impl ChunkStore for Parts<'_, '_, '_> {
    fn put_blob(&self, bytes: &[u8]) -> Result<[u8; 32], OocError> {
        match self.0.borrow_mut().add_part(bytes) {
            Ok(address) => Ok(address.to_bytes()),
            Err(e) => {
                let detail = e.to_string();
                *self.1.borrow_mut() = Some(e);
                Err(OocError::Store { code: "import_store", detail })
            }
        }
    }
    fn get_blob(&self, _: &[u8; 32], _: u64) -> Result<Vec<u8>, OocError> {
        Err(OocError::Store { code: "import_store", detail: "an import does not read back".into() })
    }
}

/// One scan as an entity: its name, its names of points and what the file says about it.
#[derive(Debug, Clone)]
pub struct Entity {
    /// Its place in the file when the import can leave scans out, so that the ID of a scan does not
    /// depend on the others that were selected.
    pub place: Option<u64>,
    pub name: UntrustedText,
    pub labels: Option<Vec<String>>,
    pub meta: CloudMeta,
}

/// Stores the chunks of every scan with points and stages each as one entity. `about` gives the
/// entity of a scan. Returns the number of entities.
pub fn stage(
    points: PointSink,
    sink: &mut StageSink<'_, '_>,
    report: &mut ReportBuilder,
    mut about: impl FnMut(ScanKey) -> Entity,
) -> Result<u64, IoError> {
    let at = Position::byte(sink.source().bytes_hashed());
    if let Some([points, most]) = points.too_large() {
        let why = format!(
            "a scan has {points} points, and a command can work with {most} of this kind. Thin the scan out in the \
             program that wrote the file, or divide it into several files, and import that"
        );
        return Err(sink.reject("scan_too_large", None, [why]));
    }
    let needed = points.commit_memory();
    sink.source().budget_mut().charge_alloc(needed, at)?;
    let store = Parts(RefCell::new(sink), RefCell::new(None));
    let clouds = points.commit(&store, at);
    let Parts(sink, refused) = store;
    if let Some(e) = refused.into_inner() {
        return Err(e);
    }
    let sink = sink.into_inner();
    let clouds = clouds?;
    let count = clouds.len() as u64;
    for cloud in clouds {
        let entity = about(cloud.scan);
        let mut manifest = Vec::new();
        cloud.manifest.write_bytes(&mut |b| manifest.extend_from_slice(b));
        let keep = |sink: &mut StageSink<'_, '_>, bytes: &[u8]| -> Result<BlobRef, IoError> {
            Ok(BlobRef { address: sink.add_part(bytes)?, bytes: bytes.len() as u64 })
        };
        let labels = match entity.labels {
            None => None,
            Some(names) => {
                let list = CValue::Arr(names.into_iter().map(CValue::Str).collect());
                let bytes = fid_canon::to_canonical_bytes(&list)
                    .map_err(|_| IoError::Malformed { at, reason: "point_labels" })?;
                Some(keep(sink, &bytes)?)
            }
        };
        let doc = CloudDoc { points: keep(sink, &manifest)?, labels, meta: entity.meta };
        let place = entity.place.unwrap_or(sink.len() as u64);
        sink.add_entity_at(place, ELEMENT_TYPE, &entity.name, &doc.to_bytes()?, at, report)?;
        let corners = [cloud.manifest.aabb.min(), cloud.manifest.aabb.max()];
        sink.size_in_metres(ElementSize::around(Counted::Points, cloud.manifest.n_points, corners));
    }
    Ok(count)
}

/// [`points`] with the errors of this crate's callers.
pub fn read(payload: &[u8], store: &dyn ChunkStore, memory: u64) -> Result<(CloudDoc, PointCloud), IoError> {
    let doc =
        CloudDoc::from_bytes(payload).ok_or(IoError::Malformed { at: Position::byte(0), reason: "cloud_document" })?;
    let cloud = points(&doc, store, memory).map_err(store_error)?;
    Ok((doc, cloud))
}
