//! GPU bridge kept separate from fid-render-oracle so its dependency tree
//! remains usable on CPU-only builders.
use fid_render::headless::{HeadlessError, Options, Renderer};
use fid_render::shade::{
    oit::Quality,
    real::{Look, Material},
};
use fid_render_oracle::{
    fixtures::fixture,
    gate::{self, Entry},
    raster::{render, Path as Route},
};
use std::{path::Path, process::ExitCode};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/viz/goldens");
const MANIFEST: &str = include_str!("../../fid-render/shaders/manifest.toml");
const REGISTRY: &str = include_str!("../../../fixtures/viz/goldens/paths.toml");

fn check(entry: &Entry, device: Option<&mut Renderer>, reason: Option<&str>) -> Result<(), String> {
    let root = Path::new(ROOT);
    let (mut scene, view) = fixture(&entry.fixture)?;
    for m in &mut scene.meshes {
        m.mode = entry.mode()?;
    }
    let quality = match entry.module.as_str() {
        "composite/weighted" => Quality::Weighted,
        "composite/k-buffer" => Quality::KBuffer(4),
        "composite/stochastic" => Quality::Stochastic,
        _ => Quality::REPORT,
    };
    let route = match entry.fixture.as_str() {
        "transp-stack" if quality == Quality::Weighted => Route::Weighted,
        "transp-stack" if quality == Quality::Stochastic => Route::Stochastic,
        "transp-stack" => Route::Transp,
        "points-grid" => Route::Points,
        "points-bins" => Route::Lut,
        "cube-clipcap" | "cube-clipbox" => Route::Clipcap,
        _ if entry.mode.contains("edges") => Route::Edges,
        _ => Route::Mesh,
    };
    let mut cpu = render(&scene, &view, entry.size, route).map_err(|e| format!("{e:?}"))?;
    let is_real = entry.module == "real";
    if is_real {
        // A body that loses no light, in light of 1 from everywhere, is as bright as that light in every place:
        // the tone curve makes 1 to 1.25 (1 + 1.25 / 80) / 2.25, which is code 198.
        for (pixel, id) in cpu.rgba.iter_mut().zip(&cpu.ids) {
            if id[0] != 0 {
                *pixel = [198, 198, 198, 255];
            }
        }
    }
    if let Some(why) = reason {
        gate::regen(root, entry, &cpu, why)?;
        if entry.id == "golden-cube" {
            let rgba: Vec<_> = cpu.rgba.iter().flatten().copied().collect();
            let sha = fid_types::Digest::from_bytes(fid_canon::digest_bytes(&rgba).0);
            std::fs::write(root.join("../golden-cube/reference.sha256"), format!("{sha}\n"))
                .map_err(|e| e.to_string())?;
        }
    }
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/golden-diffs");
    gate::verify_with_diff(root, entry, &cpu, &out)?;
    if let Some(gpu) = device {
        use fid_render::{
            frame::tier::PointRasterPath as Raster,
            lod::{
                attr::{Attributes, Material as Painted, Style},
                raster::{Chunk, PointPass},
            },
        };
        let path = match entry.module.as_str() {
            "points" => Some(Raster::TwoPass32),
            "compute64" | "subgroup64" => Some(Raster::Compute64),
            "edl" | "points/sprites" => Some(Raster::Sprites),
            _ => None,
        };
        if let Some(path) = path {
            if !gpu.supports_points(path)
                || (path == Raster::Compute64 && gpu.subgroup_points() != (entry.module == "subgroup64"))
            {
                eprintln!("{} requires unavailable adapter capabilities, CPU reference checked", entry.id);
                return Ok(());
            }
            let (_, sprites) = scene.points.first().ok_or("point fixture missing")?;
            let first = sprites.first().ok_or("empty point fixture")?;
            let pos = sprites.iter().map(|p| p.position).collect::<Vec<_>>();
            let rgb = sprites
                .iter()
                .map(|p| {
                    let [r, g, b] = p.colour;
                    [r, g, b, 1.]
                })
                .collect();
            let chunk =
                Chunk::pack(&pos, None, &vec![Attributes::default(); pos.len()]).map_err(|e| format!("{e:?}"))?;
            let style = Style { size_px: f32::from(first.size_px), edl: entry.module == "edl", ..Default::default() };
            let pass = PointPass {
                view,
                chunk,
                style,
                material: Painted::Rgb(rgb),
                render_id: first.id[0],
                index_base: 0,
                total: pos.len() as u64,
            };
            let frame = gpu.render_points(pass, Some(path)).map_err(|e| format!("{e:?}"))?;
            return gate::compare(entry, &cpu, &frame.rgba, &frame.ids, &out);
        }
        let mut options = Options { force_software: true, quality, ..Default::default() };
        if is_real {
            options.look = Look::Realistic;
            options.even_light = true;
            options.material = Material { base: [1.; 3], ..Default::default() };
        }
        let frame = gpu.render(&scene, &view, entry.size, options).map_err(|e| format!("{e:?}"))?;
        gate::compare(entry, &cpu, &frame.rgba, &frame.ids, &out)?;
    }
    Ok(())
}

fn run(args: &[String], require_gpu: bool) -> Result<(), String> {
    let (path, reason) = match args {
        [cmd, flag, path, key, why] if cmd == "regen" && flag == "--path" && key == "--reason" => {
            (path.as_str(), Some(why.as_str()))
        }
        [] => ("all", None),
        [cmd] if cmd == "check" => ("all", None),
        [cmd, flag, path] if cmd == "check" && flag == "--path" => (path.as_str(), None),
        _ => return Err("usage: fid-golden check [--path ID] | regen --path ID --reason TEXT".into()),
    };
    let entries = gate::registry(REGISTRY, MANIFEST)?;
    if path != "all" && !entries.iter().any(|e| e.id == path) {
        return Err(format!("unknown path {path}"));
    }
    let mut device = if reason.is_some() {
        None
    } else {
        match Renderer::new(true) {
            Ok(g) => Some(g),
            Err(HeadlessError::NoAdapter) if !require_gpu => {
                eprintln!("no software adapter, checking CPU goldens only");
                None
            }
            Err(e) => return Err(format!("software device {e:?}")),
        }
    };
    let mut errors = vec![];
    for entry in entries.iter().filter(|e| path == "all" || e.id == path) {
        match check(entry, device.as_mut(), reason) {
            Ok(()) => println!("{} ok", entry.id),
            Err(e) => errors.push(format!("{} {e}", entry.id)),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}
fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>(), true) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registered_paths() -> Result<(), String> {
        run(&[], cfg!(windows))
    }
}
