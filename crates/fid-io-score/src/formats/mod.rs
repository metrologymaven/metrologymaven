//! Scratch format adapters. All unitless sources are compared in metres.
//! Face order and vertex multiplicity survive normalisation.
use crate::score::{FormatNormaliser, NormalisedDoc, Result};
use fid_geo_frame::LengthUnit;
use fid_geo_types::FrameRef;
use fid_io_mesh::{obj, ply, stl, tmf, BuiltGeometry, BuiltMesh};
use fid_io_reg::{env::export::ByteSink, Budget, IoError, LimitKind, Position};
use fid_qif::json::cmd::{self, Imported};
use sha2::{Digest, Sha256};
use std::fmt::{self, Write};
mod dfq;
mod ptx;
mod step;
pub struct Formats;
pub enum Document {
    Stl(Box<BuiltMesh>),
    Ply(Box<BuiltGeometry>),
    Obj(Box<obj::ObjImportResult>),
    ThreeMf(tmf::Model),
    Ptx(NormalisedDoc),
    Qif(Box<Imported>),
    Dfq(dfq::History),
    Step(Box<step::Step>),
}
struct Output {
    bytes: Vec<u8>,
    max: u64,
}
impl ByteSink for Output {
    fn bytes_written(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn write_bytes(&mut self, buf: &[u8]) -> std::result::Result<(), IoError> {
        let value = self.bytes_written().saturating_add(buf.len() as u64);
        if value > self.max {
            return Err(IoError::LimitExceeded {
                limit: LimitKind::Bytes,
                value,
                at: Position::byte(self.bytes_written()),
            });
        }
        self.bytes.extend_from_slice(buf);
        Ok(())
    }
}
// Compare in-memory attribute columns without building another copy of every
// scalar. Only kept/lost flags leave the process. Never persist this hash.
struct Hash(Sha256);
impl Write for Hash {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.update(s.as_bytes());
        Ok(())
    }
}
fn field(doc: &mut NormalisedDoc, name: &str, value: &impl fmt::Debug) -> Result<()> {
    let mut h = Hash(Sha256::new());
    write!(&mut h, "{value:?}").map_err(|_| "malformed")?;
    doc.metadata.insert(name.into(), format!("{:x}", h.0.finalize()));
    Ok(())
}
fn reserve(b: &mut Budget, n: u64) -> Result<()> {
    b.charge_alloc(n.saturating_mul(24), Position::byte(0)).map_err(|e| e.code())
}
fn mesh(out: &mut NormalisedDoc, body: &BuiltMesh, b: &mut Budget) -> Result<()> {
    let m = &body.mesh;
    let n = m.vertex_count();
    let t = m.triangle_count();
    reserve(b, n.saturating_add(t))?;
    let offset = out.coordinates.len() as u64;
    for i in 0..n {
        out.coordinates.push(m.vertex(i).ok_or("malformed")?);
    }
    out.topology.extend(m.triangles().map(|face| face.map(|v| v + offset)));
    *out.counts.entry("meshes".into()).or_default() += 1;
    *out.counts.entry("vertices".into()).or_default() += n;
    *out.counts.entry("facets".into()).or_default() += t;
    if !m.vertex_attrs().channel_names().is_empty() {
        field(out, "attributes", m.vertex_attrs())?;
    }
    if !body.custom_attrs.is_empty() {
        field(out, "custom_attributes", &body.custom_attrs)?;
    }
    Ok(())
}
impl FormatNormaliser for Formats {
    type Document = Document;
    fn format(&self, id: &str) -> Result<&'static str> {
        match id.to_ascii_lowercase().as_str() {
            "stl" | "mesh-stl" | "mesh.stl" => Ok("stl"),
            "obj" | "mesh-obj" | "mesh.obj" => Ok("obj"),
            "ply" | "mesh-ply" | "mesh.ply" => Ok("ply"),
            "3mf" | "mesh-3mf" | "mesh.3mf" => Ok("3mf"),
            "qif-json" | "json" | "qif.json" => Ok("qif-json"),
            "results-aqdef" | "dfq" | "results.aqdef" | "aqdef" => Ok("results-aqdef"),
            "ptx" | "cloud-ptx" | "cloud.ptx" => Ok("ptx"),
            "step" | "stp" | "p21" | "cad-step" | "cad.step" => Ok("step"),
            _ => Err("format_unknown"),
        }
    }
    fn has_writer(&self, id: &str) -> bool {
        matches!(id, "stl" | "obj" | "ply" | "3mf" | "qif-json" | "results-aqdef" | "step")
    }
    fn read(&self, id: &str, bytes: &[u8], b: &mut Budget) -> Result<Document> {
        let f = FrameRef::from_bytes([0; 16]);
        let u = LengthUnit::M;
        if matches!(id, "qif-json" | "results-aqdef") {
            b.charge_bytes(bytes.len() as u64).map_err(|e| e.code())?;
            b.charge_alloc((bytes.len() as u64).saturating_mul(8), Position::byte(0)).map_err(|e| e.code())?;
        }
        Ok(match id {
            "qif-json" => Document::Qif(Box::new(cmd::import_json(bytes).map_err(|e| e.code)?)),
            "results-aqdef" => Document::Dfq(dfq::read(bytes, b)?),
            "stl" => Document::Stl(Box::new(stl::read_stl_bytes(bytes, u, f, b).map_err(|e| e.code())?.built)),
            "obj" => Document::Obj(Box::new(obj::read_obj_bytes(bytes, u, f, b).map_err(|e| e.code())?)),
            "ply" => Document::Ply(Box::new(ply::read_ply_bytes(bytes, u, f, b).map_err(|e| e.code())?.geometry)),
            "3mf" => Document::ThreeMf(tmf::read(bytes, None, false, b).map_err(|e| e.code)?),
            "ptx" => Document::Ptx(ptx::read(bytes, b)?),
            "step" => Document::Step(Box::new(step::read(bytes, b)?)),
            _ => return Err("format_unknown"),
        })
    }
    fn normalise(&self, doc: &Document, b: &mut Budget) -> Result<NormalisedDoc> {
        let mut out = NormalisedDoc::default();
        match doc {
            Document::Dfq(history) => history.normalise(&mut out)?,
            Document::Step(step) => step.normalise(&mut out, b)?,
            Document::Qif(imported) => {
                // The lossless QIF digest covers typed lexical values, IDs,
                // links and extensions, independent of removable agent hints.
                out.metadata.insert("qif_digest".into(), imported.digest.to_string());
                let mut todo = vec![&imported.model.root];
                while let Some(node) = todo.pop() {
                    b.charge_elements(1, Position::byte(0)).map_err(|e| e.code())?;
                    *out.counts.entry(node.name.clone()).or_default() += 1;
                    todo.extend(node.children.iter().rev());
                }
            }
            Document::Stl(m) => mesh(&mut out, m, b)?,
            Document::Ply(m) => match m.as_ref() {
                BuiltGeometry::Mesh(body) => mesh(&mut out, body, b)?,
                BuiltGeometry::PointSet(set) => {
                    let n = set.points.len();
                    reserve(b, n)?;
                    for i in 0..n {
                        out.coordinates.push(set.points.point(i).ok_or("malformed")?);
                    }
                    out.counts.insert("point_sets".into(), 1);
                    out.counts.insert("points".into(), n);
                    field(&mut out, "attributes", set.points.attributes())?;
                    field(&mut out, "custom_attributes", &set.custom_attrs)?;
                }
            },
            Document::Obj(m) => {
                mesh(&mut out, &m.built, b)?;
                field(&mut out, "objects", &m.object_names)?;
                field(&mut out, "groups", &m.group_names)?;
                field(&mut out, "normals", &m.normals)?;
                out.counts.insert("normals".into(), m.normals.len() as u64);
            }
            Document::ThreeMf(model) => {
                field(&mut out, "unit", &model.unit)?;
                if model.ignored_extensions > 0 {
                    out.counts.insert("extensions".into(), model.ignored_extensions);
                }
                for (i, item) in model.items.iter().enumerate() {
                    mesh(&mut out, &item.geometry, b)?;
                    field(&mut out, &format!("frames_{i}"), &item.frames)?;
                    field(&mut out, &format!("counts_{i}"), &item.geometry.counts)?;
                }
            }
            Document::Ptx(doc) => {
                reserve(b, doc.coordinates.len() as u64)?;
                return Ok(doc.clone());
            }
        }
        Ok(out)
    }
    fn write(&self, doc: &Document, max: u64) -> Result<Vec<u8>> {
        let mut sink = Output { bytes: vec![], max };
        match doc {
            Document::Stl(m) => {
                stl::write_stl_binary(&m.mesh, LengthUnit::M, &mut sink).map_err(|e| e.code())?;
            }
            Document::Ply(m) => {
                ply::write_ply(m, &Default::default(), &mut sink).map_err(|e| e.code())?;
            }
            Document::Obj(m) => {
                let opts = obj::ObjExportOptions {
                    unit: LengthUnit::M,
                    normals: !m.normals.is_empty(),
                    object_name: m
                        .object_names
                        .first()
                        .map(|name| name.as_display().to_string())
                        .unwrap_or_else(|| "mesh".into()),
                };
                obj::write_obj(&m.built.mesh, &opts, &mut sink).map_err(|e| e.code())?;
            }
            Document::ThreeMf(m) => {
                let bytes = tmf::write(&m.items, Some(m.unit)).map_err(|e| e.code)?;
                if bytes.len() as u64 > max {
                    return Err("limit_exceeded");
                }
                return Ok(bytes);
            }
            Document::Dfq(history) => sink.write_bytes(&history.write()?).map_err(|e| e.code())?,
            Document::Qif(imported) => sink
                .write_bytes(&cmd::export_json(&imported.model, false).map_err(|e| e.code)?.0)
                .map_err(|e| e.code())?,
            Document::Ptx(_) => return Err("not_applicable"),
            Document::Step(step) => return step.write(max),
        }
        Ok(sink.bytes)
    }
}
