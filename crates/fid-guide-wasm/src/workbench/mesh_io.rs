//! Pure-Rust, zero-unsafe, bounded STL (binary & ASCII) and Wavefront OBJ parser/exporter,
//! DXF R12 contour exporter, and built-in reference engineering meshes for the Live Workbench.
//!
//! All coordinates are converted to SI metres (`f64`) on ingestion and checked for finiteness.
//! Uses `BTreeMap` vertex welding on STL inputs (quantized to 1e-9 m) so watertight STL exports
//! preserve shared edges deterministically across all hosts (`D0`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use fid_geo_types::{FrameRef, Mesh};
use fid_num::f as num_f;

use crate::workbench::{base64_decode, unit_scale_m};
use crate::LabError;

/// Maximum raw uploaded mesh file size accepted in browser WASM (512 KiB).
pub const MAX_MESH_BYTES: usize = 512 * 1024;
/// Maximum triangle count accepted in browser WASM.
pub const MAX_MESH_TRIS: usize = 12_000;
/// Maximum unique vertex count accepted in browser WASM.
pub const MAX_MESH_VERTS: usize = 12_000;
/// Maximum absolute coordinate magnitude in metres (1 km).
const MAX_COORD_M: f64 = 1_000.0;

/// Wireframe, open boundary, and non-manifold edge lists.
pub type EdgeClasses = (Vec<[u64; 2]>, Vec<[u64; 2]>, Vec<[u64; 2]>);

/// Parsed raw mesh in SI metres.
#[derive(Debug, Clone)]
pub struct ParsedMesh {
    pub title: String,
    pub format: &'static str,
    pub verts_m: Vec<[f64; 3]>,
    pub tris: Vec<[u64; 3]>,
}

impl ParsedMesh {
    /// Builds a validated `fid_geo_types::Mesh` in the given frame.
    pub fn to_geo_mesh(&self, frame: FrameRef) -> Result<Mesh, LabError> {
        Mesh::from_points(frame, &self.verts_m, &self.tris).map_err(|e| LabError::new("mesh_error", e.to_string()))
    }

    /// Computes axis-aligned bounding box `([min_x, min_y, min_z], [max_x, max_y, max_z])` in metres.
    pub fn bounds_m(&self) -> ([f64; 3], [f64; 3]) {
        if self.verts_m.is_empty() {
            return ([0.0; 3], [0.0; 3]);
        }
        let mut lo = self.verts_m[0];
        let mut hi = self.verts_m[0];
        for v in &self.verts_m[1..] {
            for k in 0..3 {
                if v[k] < lo[k] {
                    lo[k] = v[k];
                }
                if v[k] > hi[k] {
                    hi[k] = v[k];
                }
            }
        }
        (lo, hi)
    }

    /// Computes total surface area (m^2) and signed enclosed volume (m^3) in deterministic order.
    pub fn area_and_signed_volume(&self) -> Result<(f64, f64), LabError> {
        let mut area = 0.0_f64;
        let mut vol6 = 0.0_f64;
        for t in &self.tris {
            let (Ok(ia), Ok(ib), Ok(ic)) = (usize::try_from(t[0]), usize::try_from(t[1]), usize::try_from(t[2])) else {
                return Err(LabError::new("mesh_error", "triangle index out of range"));
            };
            let (Some(&a), Some(&b), Some(&c)) = (self.verts_m.get(ia), self.verts_m.get(ib), self.verts_m.get(ic))
            else {
                return Err(LabError::new("mesh_error", "triangle index out of range"));
            };
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cx = ab[1] * ac[2] - ab[2] * ac[1];
            let cy = ab[2] * ac[0] - ab[0] * ac[2];
            let cz = ab[0] * ac[1] - ab[1] * ac[0];
            let norm =
                num_f::sqrt(cx * cx + cy * cy + cz * cz).map_err(|e| LabError::new("num_error", e.to_string()))?;
            area += 0.5 * norm;
            // Signed tetrahedron volume * 6 = a . (b x c)
            let bcx = b[1] * c[2] - b[2] * c[1];
            let bcy = b[2] * c[0] - b[0] * c[2];
            let bcz = b[0] * c[1] - b[1] * c[0];
            vol6 += a[0] * bcx + a[1] * bcy + a[2] * bcz;
        }
        Ok((area, vol6 / 6.0))
    }

    /// Extracts wireframe edges, open boundary edges (count == 1), and non-manifold edges (count >= 3).
    /// Caps returned wireframe edges to keep browser payloads crisp.
    pub fn classify_edges(&self, max_wire_edges: usize) -> EdgeClasses {
        let mut counts: BTreeMap<(u64, u64), u32> = BTreeMap::new();
        for t in &self.tris {
            if t[0] == t[1] || t[1] == t[2] || t[2] == t[0] {
                continue;
            }
            for (u, v) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let key = if u < v { (u, v) } else { (v, u) };
                *counts.entry(key).or_insert(0) += 1;
            }
        }
        let mut boundary = Vec::new();
        let mut nonmanifold = Vec::new();
        let mut all_edges = Vec::new();
        for (&(u, v), &cnt) in &counts {
            if cnt == 1 {
                boundary.push([u, v]);
            } else if cnt >= 3 {
                nonmanifold.push([u, v]);
            }
            all_edges.push([u, v]);
        }
        // Deterministically stride wireframe edges if mesh is very dense.
        let wire = if max_wire_edges == 0 {
            Vec::new()
        } else if all_edges.len() <= max_wire_edges {
            all_edges
        } else {
            let step = all_edges.len().div_ceil(max_wire_edges).max(1);
            all_edges.into_iter().step_by(step).take(max_wire_edges).collect()
        };
        (wire, boundary, nonmanifold)
    }
}

/// Parses a mesh from optional `mesh_base64` (binary/ASCII STL or OBJ) or `mesh_text` (ASCII STL/OBJ).
pub fn parse_mesh_bytes(raw: &[u8], unit: &str, title: &str) -> Result<ParsedMesh, LabError> {
    if raw.is_empty() {
        return Err(LabError::new("invalid_mesh", "mesh payload is empty"));
    }
    if raw.len() > MAX_MESH_BYTES {
        return Err(LabError::new("mesh_too_large", format!("mesh exceeds {MAX_MESH_BYTES} byte browser WASM cap")));
    }
    let scale = unit_scale_m(unit)?;
    // Detect binary STL strictly: length >= 84 and exact 84 + 50 * tri_count match (and not starting with valid ASCII STL).
    if raw.len() >= 84 {
        let count = u32::from_le_bytes([raw[80], raw[81], raw[82], raw[83]]) as usize;
        let expected_len = 84usize.saturating_add(count.saturating_mul(50));
        let looks_ascii_stl = looks_like_ascii_stl(raw);
        if count > 0 && expected_len == raw.len() && !looks_ascii_stl {
            return parse_binary_stl(raw, count, scale, title);
        }
    }
    let text = std::str::from_utf8(raw).map_err(|_| {
        LabError::new("invalid_mesh", "unrecognized binary format (expected binary STL, ASCII STL, or OBJ)")
    })?;
    if looks_like_ascii_stl(raw) {
        parse_ascii_stl(text, scale, title)
    } else {
        parse_obj(text, scale, title)
    }
}

/// Decodes base64 mesh bytes and parses them.
pub fn parse_mesh_base64(b64: &str, unit: &str, title: &str) -> Result<ParsedMesh, LabError> {
    let raw = base64_decode(b64, MAX_MESH_BYTES)?;
    parse_mesh_bytes(&raw, unit, title)
}

fn looks_like_ascii_stl(raw: &[u8]) -> bool {
    let Ok(s) = std::str::from_utf8(raw) else {
        return false;
    };
    let trimmed = s.trim_start();
    trimmed.starts_with("solid") && trimmed.contains("facet normal") && trimmed.contains("vertex")
}

fn check_point(p: [f64; 3]) -> Result<[f64; 3], LabError> {
    for c in p {
        if !c.is_finite() || c.abs() > MAX_COORD_M {
            return Err(LabError::new("invalid_mesh", "mesh contains non-finite or out-of-range coordinate"));
        }
    }
    Ok([canon_zero(p[0]), canon_zero(p[1]), canon_zero(p[2])])
}

fn canon_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

fn weld_vertex(p: [f64; 3], verts: &mut Vec<[f64; 3]>, map: &mut BTreeMap<[i64; 3], u64>) -> Result<u64, LabError> {
    let p = check_point(p)?;
    // 1 nm quantization key for deterministic STL vertex welding.
    let key = [(p[0] * 1e9).round() as i64, (p[1] * 1e9).round() as i64, (p[2] * 1e9).round() as i64];
    if let Some(&idx) = map.get(&key) {
        return Ok(idx);
    }
    if verts.len() >= MAX_MESH_VERTS {
        return Err(LabError::new("mesh_too_large", format!("mesh exceeds {MAX_MESH_VERTS} unique vertices")));
    }
    let idx = u64::try_from(verts.len()).map_err(|_| LabError::new("mesh_too_large", "vertex index overflow"))?;
    verts.push(p);
    map.insert(key, idx);
    Ok(idx)
}

fn read_f32_le(bytes: &[u8], off: usize) -> Result<f64, LabError> {
    let slice = bytes.get(off..off + 4).ok_or_else(|| LabError::new("invalid_mesh", "truncated binary STL record"))?;
    let val = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
    Ok(f64::from(val))
}

fn parse_binary_stl(raw: &[u8], count: usize, scale: f64, title: &str) -> Result<ParsedMesh, LabError> {
    if count == 0 {
        return Err(LabError::new("invalid_mesh", "binary STL contains zero triangles"));
    }
    if count > MAX_MESH_TRIS {
        return Err(LabError::new(
            "mesh_too_large",
            format!("binary STL has {count} triangles (browser WASM cap is {MAX_MESH_TRIS})"),
        ));
    }
    let mut verts = Vec::new();
    let mut map = BTreeMap::new();
    let mut tris = Vec::with_capacity(count);
    for i in 0..count {
        let base = 84 + i * 50;
        // Skip 12-byte facet normal; read 3 vertices (each 12 bytes).
        let mut tri = [0u64; 3];
        for (k, slot) in tri.iter_mut().enumerate() {
            let voff = base + 12 + k * 12;
            let p = [
                read_f32_le(raw, voff)? * scale,
                read_f32_le(raw, voff + 4)? * scale,
                read_f32_le(raw, voff + 8)? * scale,
            ];
            *slot = weld_vertex(p, &mut verts, &mut map)?;
        }
        tris.push(tri);
    }
    Ok(ParsedMesh { title: title.to_string(), format: "stl_binary", verts_m: verts, tris })
}

fn parse_ascii_stl(text: &str, scale: f64, title: &str) -> Result<ParsedMesh, LabError> {
    let mut verts = Vec::new();
    let mut map = BTreeMap::new();
    let mut tris = Vec::new();
    let mut cur: Vec<u64> = Vec::with_capacity(3);
    let mut in_loop = false;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let mut toks = t.split_whitespace();
        let Some(head) = toks.next() else {
            continue;
        };
        if head == "outer" && toks.next() == Some("loop") {
            if in_loop || !cur.is_empty() {
                return Err(LabError::new("invalid_mesh", "nested or unclosed ASCII STL outer loop"));
            }
            in_loop = true;
        } else if head == "endloop" {
            if !in_loop || cur.len() != 3 {
                return Err(LabError::new("invalid_mesh", "ASCII STL loop must contain exactly 3 vertices"));
            }
            if tris.len() >= MAX_MESH_TRIS {
                return Err(LabError::new("mesh_too_large", format!("ASCII STL exceeds {MAX_MESH_TRIS} triangles")));
            }
            tris.push([cur[0], cur[1], cur[2]]);
            cur.clear();
            in_loop = false;
        } else if head == "vertex" {
            if !in_loop {
                return Err(LabError::new("invalid_mesh", "ASCII STL vertex outside outer loop"));
            }
            let parts: Vec<&str> = toks.collect();
            if parts.len() != 3 {
                return Err(LabError::new("invalid_mesh", "malformed ASCII STL vertex line"));
            }
            let x = parts[0].parse::<f64>().map_err(|_| LabError::new("invalid_mesh", "bad STL vertex X"))?;
            let y = parts[1].parse::<f64>().map_err(|_| LabError::new("invalid_mesh", "bad STL vertex Y"))?;
            let z = parts[2].parse::<f64>().map_err(|_| LabError::new("invalid_mesh", "bad STL vertex Z"))?;
            let idx = weld_vertex([x * scale, y * scale, z * scale], &mut verts, &mut map)?;
            if cur.len() >= 3 {
                return Err(LabError::new("invalid_mesh", "ASCII STL facet has more than 3 vertices"));
            }
            cur.push(idx);
        } else if head.starts_with("vertex") {
            return Err(LabError::new("invalid_mesh", "malformed ASCII STL vertex keyword"));
        }
    }
    if in_loop || !cur.is_empty() {
        return Err(LabError::new("invalid_mesh", "truncated ASCII STL facet at end of file"));
    }
    if tris.is_empty() {
        return Err(LabError::new("invalid_mesh", "ASCII STL contains zero triangles"));
    }
    Ok(ParsedMesh { title: title.to_string(), format: "stl_ascii", verts_m: verts, tris })
}

fn parse_obj(text: &str, scale: f64, title: &str) -> Result<ParsedMesh, LabError> {
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let mut it = t.split_whitespace();
        let Some(tag) = it.next() else {
            continue;
        };
        if tag == "v" {
            let coords: Vec<&str> = it.collect();
            if coords.len() < 3 {
                return Err(LabError::new("invalid_mesh", "OBJ vertex requires 3 coordinates"));
            }
            let x = coords[0].parse::<f64>().map_err(|_| LabError::new("invalid_mesh", "bad OBJ vertex X"))?;
            let y = coords[1].parse::<f64>().map_err(|_| LabError::new("invalid_mesh", "bad OBJ vertex Y"))?;
            let z = coords[2].parse::<f64>().map_err(|_| LabError::new("invalid_mesh", "bad OBJ vertex Z"))?;
            if verts.len() >= MAX_MESH_VERTS {
                return Err(LabError::new("mesh_too_large", format!("OBJ exceeds {MAX_MESH_VERTS} vertices")));
            }
            verts.push(check_point([x * scale, y * scale, z * scale])?);
        } else if tag == "f" {
            let mut face_idx: Vec<u64> = Vec::new();
            for tok in it {
                let first = tok.split('/').next().unwrap_or("");
                let raw_i = first
                    .parse::<i64>()
                    .map_err(|_| LabError::new("invalid_mesh", "malformed OBJ face vertex index"))?;
                let resolved = if raw_i > 0 {
                    u64::try_from(raw_i - 1).map_err(|_| LabError::new("invalid_mesh", "OBJ index underflow"))?
                } else if raw_i < 0 {
                    let n =
                        i64::try_from(verts.len()).map_err(|_| LabError::new("invalid_mesh", "OBJ index overflow"))?;
                    let r = n + raw_i;
                    if r < 0 {
                        return Err(LabError::new("invalid_mesh", "negative OBJ face index out of range"));
                    }
                    u64::try_from(r).map_err(|_| LabError::new("invalid_mesh", "OBJ index out of range"))?
                } else {
                    return Err(LabError::new("invalid_mesh", "OBJ face index 0 is invalid"));
                };
                if usize::try_from(resolved).map_or(true, |idx| idx >= verts.len()) {
                    return Err(LabError::new("invalid_mesh", "OBJ face references non-existent vertex"));
                }
                face_idx.push(resolved);
            }
            if face_idx.len() < 3 {
                return Err(LabError::new("invalid_mesh", "OBJ face requires at least 3 vertices"));
            }
            // Fan triangulate polygon faces deterministically: (0, k, k+1).
            for k in 1..(face_idx.len() - 1) {
                if tris.len() >= MAX_MESH_TRIS {
                    return Err(LabError::new("mesh_too_large", format!("OBJ exceeds {MAX_MESH_TRIS} triangles")));
                }
                tris.push([face_idx[0], face_idx[k], face_idx[k + 1]]);
            }
        }
    }
    if tris.is_empty() {
        return Err(LabError::new("invalid_mesh", "OBJ contains zero triangles (expected STL or Wavefront OBJ)"));
    }
    Ok(ParsedMesh { title: title.to_string(), format: "obj", verts_m: verts, tris })
}

/// Serializes a mesh in millimetres as deterministic ASCII STL.
pub fn to_ascii_stl_mm(name: &str, verts_m: &[[f64; 3]], tris: &[[u64; 3]]) -> Result<String, LabError> {
    let mut out = String::new();
    let safe_name: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    let hdr = if safe_name.is_empty() { "metrologymaven_mesh" } else { &safe_name };
    let _ = writeln!(out, "solid {hdr}");
    for t in tris {
        let (Ok(ia), Ok(ib), Ok(ic)) = (usize::try_from(t[0]), usize::try_from(t[1]), usize::try_from(t[2])) else {
            return Err(LabError::new("mesh_error", "invalid vertex index"));
        };
        let (Some(&a), Some(&b), Some(&c)) = (verts_m.get(ia), verts_m.get(ib), verts_m.get(ic)) else {
            return Err(LabError::new("mesh_error", "invalid vertex index"));
        };
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nx = ab[1] * ac[2] - ab[2] * ac[1];
        let ny = ab[2] * ac[0] - ab[0] * ac[2];
        let nz = ab[0] * ac[1] - ab[1] * ac[0];
        let len = num_f::sqrt(nx * nx + ny * ny + nz * nz).map_err(|e| LabError::new("num_error", e.to_string()))?;
        let (ux, uy, uz) = if len > 1e-18 {
            (canon_zero(nx / len), canon_zero(ny / len), canon_zero(nz / len))
        } else {
            (0.0, 0.0, 1.0)
        };
        let _ = writeln!(out, "  facet normal {ux:.6} {uy:.6} {uz:.6}");
        let _ = writeln!(out, "    outer loop");
        for p in [a, b, c] {
            let _ = writeln!(
                out,
                "      vertex {:.6} {:.6} {:.6}",
                canon_zero(p[0] * 1e3),
                canon_zero(p[1] * 1e3),
                canon_zero(p[2] * 1e3)
            );
        }
        let _ = writeln!(out, "    endloop");
        let _ = writeln!(out, "  endfacet");
    }
    let _ = writeln!(out, "endsolid {hdr}");
    Ok(out)
}

/// Serializes a mesh in millimetres as deterministic Wavefront OBJ.
pub fn to_obj_mm(name: &str, verts_m: &[[f64; 3]], tris: &[[u64; 3]]) -> String {
    let mut out = String::new();
    let safe_name: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    let hdr = if safe_name.is_empty() { "metrologymaven_mesh" } else { &safe_name };
    let _ = writeln!(out, "# Metrology Maven deterministic OBJ export (units: mm)");
    let _ = writeln!(out, "o {hdr}");
    for v in verts_m {
        let _ = writeln!(
            out,
            "v {:.6} {:.6} {:.6}",
            canon_zero(v[0] * 1e3),
            canon_zero(v[1] * 1e3),
            canon_zero(v[2] * 1e3)
        );
    }
    for t in tris {
        let _ = writeln!(out, "f {} {} {}", t[0].saturating_add(1), t[1].saturating_add(1), t[2].saturating_add(1));
    }
    out
}

/// Serializes 2D cross-section line segments (in mm) across one or more planes as ASCII DXF R12.
pub fn to_dxf_r12_mm(planes_segments_mm: &[(usize, Vec<[[f64; 2]; 2]>)]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC");
    let _ = writeln!(out, "0\nSECTION\n2\nENTITIES");
    for (plane_idx, segs) in planes_segments_mm {
        let layer = format!("SECTION_{:02}", plane_idx + 1);
        for seg in segs {
            let _ = writeln!(
                out,
                "0\nLINE\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n0.0\n11\n{:.6}\n21\n{:.6}\n31\n0.0",
                seg[0][0], seg[0][1], seg[1][0], seg[1][1]
            );
        }
    }
    let _ = writeln!(out, "0\nENDSEC\n0\nEOF");
    out
}

/// Built-in reference meshes for the Mesh Quality & Section Slicer tools.
pub fn builtin_mesh(preset: &str) -> Result<ParsedMesh, LabError> {
    match preset {
        "stepped_housing" => Ok(build_stepped_housing()),
        "flange_ring" => build_flange_ring(),
        "defective_bracket" => Ok(build_defective_bracket()),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown mesh preset `{other}` (use stepped_housing, flange_ring, or defective_bracket)"),
        )),
    }
}

/// Watertight closed L-stepped aerospace housing (60 × 44 × 22 mm, V=12, E=30, F=20, chi=2).
pub fn build_stepped_housing() -> ParsedMesh {
    let prof: [[f64; 2]; 6] =
        [[0.000, 0.000], [0.060, 0.000], [0.060, 0.012], [0.028, 0.012], [0.028, 0.022], [0.000, 0.022]];
    let mut verts_m = Vec::with_capacity(12);
    for p in &prof {
        verts_m.push([p[0], 0.0, p[1]]);
    }
    for p in &prof {
        verts_m.push([p[0], 0.044, p[1]]);
    }
    let tris = vec![
        [0, 1, 2],
        [0, 2, 3],
        [0, 3, 4],
        [0, 4, 5],
        [6, 8, 7],
        [6, 9, 8],
        [6, 10, 9],
        [6, 11, 10],
        [0, 6, 7],
        [0, 7, 1],
        [1, 7, 8],
        [1, 8, 2],
        [2, 8, 9],
        [2, 9, 3],
        [3, 9, 10],
        [3, 10, 4],
        [4, 10, 11],
        [4, 11, 5],
        [5, 11, 6],
        [5, 6, 0],
    ];
    ParsedMesh { title: "Stepped Aerospace Housing (Watertight)".to_string(), format: "preset", verts_m, tris }
}

/// Watertight annular aerospace flange ring (OD 60 mm, ID 30 mm, height 16 mm, genus-1 torus topology chi=0).
fn build_flange_ring() -> Result<ParsedMesh, LabError> {
    let n = 24usize;
    let r_out = 0.030;
    let r_in = 0.015;
    let h = 0.016;
    let mut verts_m = Vec::with_capacity(n * 4);
    // Ring layout per k in 0..n:
    // 0*n + k: outer bottom (z=0), 1*n + k: outer top (z=h)
    // 2*n + k: inner bottom (z=0), 3*n + k: inner top (z=h)
    let mut cos_v = Vec::with_capacity(n);
    let mut sin_v = Vec::with_capacity(n);
    for k in 0..n {
        let th = (k as f64) * core::f64::consts::TAU / (n as f64);
        cos_v.push(num_f::cos(th).map_err(|e| LabError::new("num_error", e.to_string()))?);
        sin_v.push(num_f::sin(th).map_err(|e| LabError::new("num_error", e.to_string()))?);
    }
    for (r, z) in [(r_out, 0.0), (r_out, h), (r_in, 0.0), (r_in, h)] {
        for k in 0..n {
            verts_m.push([r * cos_v[k], r * sin_v[k], z]);
        }
    }
    let mut tris = Vec::with_capacity(n * 8);
    let nu = n as u64;
    for k in 0..nu {
        let kn = (k + 1) % nu;
        let ob0 = k;
        let ob1 = kn;
        let ot0 = nu + k;
        let ot1 = nu + kn;
        let ib0 = 2 * nu + k;
        let ib1 = 2 * nu + kn;
        let it0 = 3 * nu + k;
        let it1 = 3 * nu + kn;
        // Outer wall (+radial)
        tris.push([ob0, ob1, ot1]);
        tris.push([ob0, ot1, ot0]);
        // Inner bore wall (-radial)
        tris.push([ib0, it1, ib1]);
        tris.push([ib0, it0, it1]);
        // Top cap (+Z)
        tris.push([it0, ot0, ot1]);
        tris.push([it0, ot1, it1]);
        // Bottom cap (-Z)
        tris.push([ib0, ob1, ob0]);
        tris.push([ib0, ib1, ob1]);
    }
    Ok(ParsedMesh { title: "Machined Flange Ring (Genus-1 Watertight)".to_string(), format: "preset", verts_m, tris })
}

/// Intentionally defective scan mesh with:
/// - 1 open hole (missing top-deck triangles -> 4 boundary edges / 1 boundary loop)
/// - 1 non-manifold fin attached to an interior edge (3 incident triangles -> nonmanifold_edges = 1)
/// - 1 degenerate zero-area sliver triangle
fn build_defective_bracket() -> ParsedMesh {
    let mut m = build_stepped_housing();
    m.title = "Defective Scan Mesh (Open Hole + Non-Manifold Fin + Sliver)".to_string();
    // Remove upper-deck top triangles `[4, 10, 11]` and `[4, 11, 5]` to create an open scan hole.
    let drop_set: BTreeSet<[u64; 3]> = BTreeSet::from([[4, 10, 11], [4, 11, 5]]);
    m.tris.retain(|t| !drop_set.contains(t));
    // Add an extra vertex protruding above the lower deck edge (2, 8) to form a 3-face non-manifold fin.
    let fin_v = m.verts_m.len() as u64;
    m.verts_m.push([0.044, 0.022, 0.024]);
    m.tris.push([2, 8, fin_v]);
    // Add a zero-area collinear degenerate triangle.
    let deg_v = m.verts_m.len() as u64;
    m.verts_m.push([0.030, 0.000, 0.000]); // midpoint of (0, 1)
    m.tris.push([0, 1, deg_v]);
    m
}
