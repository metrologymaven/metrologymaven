//! The comparison policy has no device dependency. The fid-golden CLI supplies
//! the software-adapter frame while these routines own the independent reference.
use crate::raster::Image;
use fid_types::Digest;
use fid_view_state::draw::{Id, MeshDisplayMode as Mode};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::Path,
};

/// Says that a test did not run its check on an adapter, because the host has none: no graphics card and no software
/// Vulkan. The line
/// goes straight to the error stream, because `cargo test` hides what a passing test prints. With
/// `FID_REQUIRE_GPU=1` it is an error, so that a skipped check cannot count as a passed one.
pub fn unchecked(what: &str) -> Result<(), String> {
    let line = format!("NOT CHECKED, this host has no adapter, not even software Vulkan: {what}\n");
    std::io::stderr().write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    if std::env::var_os("FID_REQUIRE_GPU").is_some_and(|v| v == "1") {
        return Err(line);
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub fixture: String,
    pub module: String,
    pub mode: String,
    pub size: [u32; 2],
    pub tol_rgba: [u8; 4],
    pub exclude: BTreeSet<usize>,
}
impl Entry {
    pub fn mode(&self) -> Result<Mode, String> {
        match self.mode.as_str() {
            "shaded" => Ok(Mode::Shaded),
            "shaded-edges" => Ok(Mode::ShadedEdges),
            "wireframe" => Ok(Mode::Wireframe),
            "hidden-line" => Ok(Mode::HiddenLine),
            "matcap" => Ok(Mode::MatCap),
            "zebra" => Ok(Mode::Zebra),
            "curvature" => Ok(Mode::Curvature),
            _ => Err("unsupported mode".into()),
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Paths {
    path: Vec<Entry>,
}
#[derive(Deserialize)]
struct Manifest {
    module: Vec<Module>,
}
#[derive(Deserialize)]
struct Module {
    path: String,
}

pub fn registry(text: &str, manifest: &str) -> Result<Vec<Entry>, String> {
    if text.len() > 1_048_576 || manifest.len() > 1_048_576 {
        return Err("MaskMalformed".into());
    }
    let paths: Paths = toml::from_str(text).map_err(|e| e.to_string())?;
    let manifest: Manifest = toml::from_str(manifest).map_err(|e| e.to_string())?;
    let mut ids = BTreeSet::new();
    for entry in &paths.path {
        let id = &entry.id;
        if entry.size.iter().any(|n| !(16..=4096).contains(n))
            || id.is_empty()
            || id.len() > 128
            || !id.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
            || !ids.insert(id)
            || entry.exclude.last().is_some_and(|i| *i >= (entry.size[0] * entry.size[1]) as usize)
            || entry.exclude.len() * 10 > (entry.size[0] * entry.size[1]) as usize
        {
            return Err(format!("MaskMalformed {id}"));
        }
        entry.mode()?;
    }
    for module in manifest.module {
        let stem = Path::new(&module.path).file_stem().and_then(|s| s.to_str()).ok_or("malformed shader path")?;
        // The composite module exposes several independent pipelines.
        // Each needs its own fixture, reference, and exercised GPU option.
        if stem == "composite" {
            for route in ["composite", "composite/weighted", "composite/k-buffer", "composite/stochastic"] {
                if !paths.path.iter().any(|e| e.module == route && e.fixture == "transp-stack") {
                    return Err(format!("unregistered shader pass {route}"));
                }
            }
        }
        if !paths.path.iter().any(|e| e.module == stem) {
            return Err(format!("unregistered shader pass {stem}"));
        }
    }
    Ok(paths.path)
}

fn sha(bytes: &[u8]) -> String {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0).to_string()
}
fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{} {e}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err("file too large".into());
    }
    Ok(bytes)
}
fn png(size: [u32; 2], pixels: &[[u8; 4]]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size[0], size[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    let raw: Vec<u8> = pixels.iter().flatten().copied().collect();
    writer.write_image_data(&raw).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}
fn seal(entry: &Entry, bytes: &[u8], reference: &Image) -> String {
    let ids: Vec<u8> = reference.ids.iter().flatten().flat_map(|i| i.to_le_bytes()).collect();
    format!("{} {} {} {}", entry.id, sha(bytes), sha(format!("{entry:?}").as_bytes()), sha(&ids))
}
pub fn regen(root: &Path, entry: &Entry, reference: &Image, reason: &str) -> Result<(), String> {
    if reason.trim().is_empty() || reason.len() > 512 || reason.chars().any(char::is_control) {
        return Err("expected a reason on one line".into());
    }
    let bytes = png(entry.size, &reference.rgba)?;
    let line = seal(entry, &bytes, reference);
    let mut log =
        fs::OpenOptions::new().append(true).create(true).open(root.join("CHANGELOG")).map_err(|e| e.to_string())?;
    fs::write(root.join(format!("{}.png", entry.id)), bytes).map_err(|e| e.to_string())?;
    writeln!(log, "{line} {reason}").map_err(|e| e.to_string())
}
pub fn verify(root: &Path, entry: &Entry, reference: &Image) -> Result<(), String> {
    let bytes = read(&root.join(format!("{}.png", entry.id)), 80 * 1024 * 1024)?;
    let log = String::from_utf8(read(&root.join("CHANGELOG"), 4 * 1024 * 1024)?).map_err(|e| e.to_string())?;
    let latest = log.lines().rev().find(|line| line.split_whitespace().next() == Some(entry.id.as_str()));
    if !latest.is_some_and(|s| {
        s.strip_prefix(&seal(entry, &bytes, reference)).is_some_and(|v| v.starts_with(' ') && !v.trim().is_empty())
    }) {
        return Err(format!("{} changed golden, IDs or mask without changelog", entry.id));
    }
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().map_err(|e| e.to_string())?;
    if reader.info().width != entry.size[0] || reader.info().height != entry.size[1] {
        return Err(format!("{} wrong dimensions", entry.id));
    }
    let mut dst = vec![0u8; reference.rgba.len() * 4];
    let frame = reader.next_frame(&mut dst).map_err(|e| e.to_string())?;
    if frame.color_type != png::ColorType::Rgba
        || frame.bit_depth != png::BitDepth::Eight
        || dst.iter().copied().ne(reference.rgba.iter().flatten().copied())
    {
        return Err(format!("{} CPU golden drift", entry.id));
    }
    Ok(())
}

/// Write diagnostics before returning a CPU drift error. The reference PNG
/// stores colours, while IDs have a separate hash in the signed-off changelog.
pub fn verify_with_diff(root: &Path, entry: &Entry, reference: &Image, out: &Path) -> Result<(), String> {
    let Err(reason) = verify(root, entry, reference) else { return Ok(()) };
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    fs::write(out.join(format!("{}.txt", entry.id)), &reason).map_err(|e| e.to_string())?;
    let bytes = read(&root.join(format!("{}.png", entry.id)), 80 * 1024 * 1024)?;
    let Ok(mut reader) = png::Decoder::new(std::io::Cursor::new(bytes)).read_info() else { return Err(reason) };
    if [reader.info().width, reader.info().height] != entry.size {
        return Err(reason);
    }
    let mut raw = vec![0; reference.rgba.len() * 4];
    let Ok(frame) = reader.next_frame(&mut raw) else { return Err(reason) };
    if frame.color_type != png::ColorType::Rgba || frame.bit_depth != png::BitDepth::Eight {
        return Err(reason);
    }
    let pixels: Vec<[u8; 4]> = raw.chunks_exact(4).map(|a| [a[0], a[1], a[2], a[3]]).collect();
    let mut exact = entry.clone();
    exact.tol_rgba = [0; 4];
    exact.exclude.clear();
    if let Err(diff) = compare(&exact, reference, &pixels, &reference.ids, out) {
        let report = format!("{reason}, {diff}");
        fs::write(out.join(format!("{}.txt", entry.id)), &report).map_err(|e| e.to_string())?;
        return Err(report);
    }
    Err(reason)
}

pub fn compare(entry: &Entry, reference: &Image, rgba: &[[u8; 4]], ids: &[Id], out: &Path) -> Result<(), String> {
    let n = entry.size[0] as usize * entry.size[1] as usize;
    if [reference.rgba.len(), reference.ids.len(), rgba.len(), ids.len()].iter().any(|&k| k != n) {
        return Err("SizeMismatch".into());
    }
    let mut diff = vec![[0, 0, 0, 255]; n];
    let mut count = 0;
    let mut peak = [0u8; 4];
    let mut first = None;
    for i in 0..n {
        if entry.exclude.contains(&i) {
            continue;
        }
        let different = reference.ids[i] != ids[i];
        if different || (0..4).any(|k| reference.rgba[i][k].abs_diff(rgba[i][k]) > entry.tol_rgba[k]) {
            diff[i] = if different { [255, 40, 10, 255] } else { [255, 200, 0, 255] };
            count += 1;
            first.get_or_insert((i, reference.rgba[i], rgba[i], reference.ids[i], ids[i]));
            for (k, p) in peak.iter_mut().enumerate() {
                *p = (*p).max(reference.rgba[i][k].abs_diff(rgba[i][k]));
            }
        }
    }
    if count == 0 {
        return Ok(());
    }
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let path = out.join(format!("{}-diff.png", entry.id));
    fs::write(&path, png(entry.size, &diff)?).map_err(|e| e.to_string())?;
    let report = format!(
        "{} {} {count} failing pixels, peak {peak:?}, first {first:?}, {}",
        entry.id,
        entry.fixture,
        path.display()
    );
    fs::write(out.join(format!("{}.txt", entry.id)), &report).map_err(|e| e.to_string())?;
    Err(report)
}
