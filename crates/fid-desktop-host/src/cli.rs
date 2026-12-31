//! Scriptable CLI and interactive line-oriented JSON REPL for `fid-desktop` (`D-070`).

#![forbid(unsafe_code)]

use crate::compare::validate_tol_um;
use crate::error::DesktopError;
use crate::ingest::{read_regular_bounded, MAX_IMPORT_BYTES};
use crate::session::{verify_package_bytes, DesktopSession};
use crate::viewport::{write_regular_file, ViewPreset, ViewportRenderConfig};
use crate::window::{run_headless_window_smoke_with_html, run_native_window, WindowConfig};
use fid_canon::{to_canonical_bytes, CValue};
use fid_capture::rec::policy::MediaKind;
use fid_geo_frame::LengthUnit;
use fid_shell::{ThemeId, UiScale};
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

const USAGE: &str = "\
Metrology Maven Native Desktop Studio (fid-desktop, D-070 / D-073 Wave 3)
usage:
  fid-desktop [open] [<cad> [<scan>] | --input <path> | --demo | --sample housing|bracket] [--unit m|mm|in] [--cad-unit m|mm|in] [--scan-unit m|mm|in] [--allow-partial-scale] [--tol-um <1..5000> | --tol <0.001..5>] [--theme light|dark|hc|floor] [--scale 100|125|150|175|200] [--view iso|top|front|side] [--size WxH] [--ssao on|off] [--software] [--out-dir <dir>] [--headless-smoke --out <file.png> [--out-html <file.html>]] [--json]
  fid-desktop <path1> [<path2>]  (shorthand for open / 2-file compare)
  fid-desktop info [--json]
  fid-desktop inspect [--input <path> | --demo] --out <dir> [--unit m|mm|in] [--theme light|dark|hc|floor] [--scale 75|100|125|150|175|200] [--view iso|top|front|side] [--size WxH] [--ssao on|off] [--json]
  fid-desktop render [--input <path> | --demo] --out <file.png> [--unit m|mm|in] [--view iso|top|front|side] [--size WxH] [--ssao on|off] [--json]
  fid-desktop verify <package.zip> [--json]
  fid-desktop audit-ui --out <dir> [--repo-root <dir>] [--json]
  fid-desktop repl";

/// Executes the desktop host CLI and returns the process exit code (`0`, `1`, or `2`).
pub fn run_cli(args: &[String]) -> u8 {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    match dispatch_cli(args, &mut stdout) {
        Ok(()) => 0,
        Err(err) => {
            let _ = writeln!(stderr, "fid-desktop: {err}");
            err.exit_code()
        }
    }
}

/// Dispatches CLI arguments into `out`, returning a typed [`DesktopError`] on failure.
pub fn dispatch_cli(args: &[String], out: &mut dyn Write) -> Result<(), DesktopError> {
    let Some(cmd) = args.first().map(String::as_str) else {
        // Double-clicking `fid-desktop` or running with zero arguments launches the Studio directly!
        return cmd_open(&[], out);
    };
    match cmd {
        "-h" | "--help" | "help" => {
            writeln!(out, "{USAGE}")?;
            Ok(())
        }
        "open" | "gui" | "studio" => cmd_open(&args[1..], out),
        "info" => cmd_info(&args[1..], out),
        "inspect" => cmd_inspect(&args[1..], out),
        "render" => cmd_render(&args[1..], out),
        "verify" => cmd_verify(&args[1..], out),
        "audit-ui" => cmd_audit_ui(&args[1..], out),
        "repl" => {
            let stdin = io::stdin();
            run_repl(stdin.lock(), out)
        }
        other if looks_like_geometry_arg(other) => cmd_open(args, out),
        other => Err(DesktopError::Usage(format!("unknown subcommand '{other}'\n{USAGE}"))),
    }
}

fn looks_like_geometry_arg(arg: &str) -> bool {
    if arg.starts_with('-') {
        return false;
    }
    let p = Path::new(arg);
    if p.is_file() {
        return true;
    }
    matches!(
        p.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref(),
        Some(
            "stl"
                | "obj"
                | "ply"
                | "las"
                | "e57"
                | "stp"
                | "step"
                | "glb"
                | "gltf"
                | "off"
                | "xyz"
                | "asc"
                | "pts"
                | "csv"
        )
    )
}

fn cmd_open(args: &[String], out: &mut dyn Write) -> Result<(), DesktopError> {
    let mut cfg = WindowConfig::default();
    let mut headless_smoke = false;
    let mut out_png: Option<PathBuf> = None;
    let mut out_html: Option<PathBuf> = None;
    let mut json = false;
    let mut explicit_demo_or_sample = false;
    let mut positional_count = 0usize;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--demo" => {
                explicit_demo_or_sample = true;
                cfg.use_bracket_demo = false;
                i += 1;
            }
            "--sample" => {
                explicit_demo_or_sample = true;
                let raw = next_arg(args, i, "--sample")?;
                match raw.trim().to_ascii_lowercase().as_str() {
                    "housing" | "compare" | "stepped_block" => {
                        cfg.use_bracket_demo = false;
                    }
                    "bracket" | "gdt" => {
                        cfg.use_bracket_demo = true;
                    }
                    other => {
                        return Err(DesktopError::Usage(format!(
                            "unknown --sample '{other}' (expected housing or bracket)"
                        )));
                    }
                }
                i += 2;
            }
            "--input" => {
                cfg.input_path = Some(PathBuf::from(next_arg(args, i, "--input")?));
                cfg.explicit_roles = true;
                i += 2;
            }
            "--scan" => {
                cfg.scan_path = Some(PathBuf::from(next_arg(args, i, "--scan")?));
                cfg.explicit_roles = true;
                i += 2;
            }
            "--unit" => {
                cfg.unit = Some(parse_unit(next_arg(args, i, "--unit")?)?);
                i += 2;
            }
            "--cad-unit" => {
                cfg.cad_unit = Some(parse_unit(next_arg(args, i, "--cad-unit")?)?);
                i += 2;
            }
            "--scan-unit" => {
                cfg.scan_unit = Some(parse_unit(next_arg(args, i, "--scan-unit")?)?);
                i += 2;
            }
            "--tol-um" => {
                let raw = next_arg(args, i, "--tol-um")?;
                let v = raw.parse::<f64>().map_err(|_| DesktopError::Usage(format!("invalid --tol-um '{raw}'")))?;
                cfg.tol_um = validate_tol_um(v)?;
                i += 2;
            }
            "--tol" => {
                let raw = next_arg(args, i, "--tol")?;
                let v_mm = raw.parse::<f64>().map_err(|_| DesktopError::Usage(format!("invalid --tol '{raw}'")))?;
                cfg.tol_um = validate_tol_um(v_mm * 1000.0)?;
                i += 2;
            }
            "--theme" => {
                cfg.theme = parse_theme(next_arg(args, i, "--theme")?)?;
                i += 2;
            }
            "--scale" => {
                let raw = next_arg(args, i, "--scale")?;
                let pct: u32 = raw.parse().map_err(|_| DesktopError::Usage(format!("invalid --scale '{raw}'")))?;
                if !matches!(pct, 100 | 125 | 150 | 175 | 200) {
                    return Err(DesktopError::Usage("--scale must be one of 100, 125, 150, 175, or 200".to_string()));
                }
                cfg.scale_factor = f64::from(pct) / 100.0;
                i += 2;
            }
            "--view" => {
                let raw = next_arg(args, i, "--view")?;
                cfg.preset =
                    ViewPreset::parse(raw).ok_or_else(|| DesktopError::Usage(format!("invalid --view '{raw}'")))?;
                i += 2;
            }
            "--size" => {
                let (w, h) = parse_size(next_arg(args, i, "--size")?)?;
                cfg.width = w;
                cfg.height = h;
                i += 2;
            }
            "--ssao" => {
                cfg.ssao = parse_on_off(next_arg(args, i, "--ssao")?)?;
                i += 2;
            }
            "--software" => {
                cfg.force_software = true;
                i += 1;
            }
            "--out-dir" => {
                cfg.screenshot_dir = PathBuf::from(next_arg(args, i, "--out-dir")?);
                i += 2;
            }
            "--allow-partial-scale" => {
                cfg.allow_partial_scale = true;
                i += 1;
            }
            "--headless-smoke" => {
                headless_smoke = true;
                i += 1;
            }
            "--out" => {
                out_png = Some(PathBuf::from(next_arg(args, i, "--out")?));
                i += 2;
            }
            "--out-html" => {
                out_html = Some(PathBuf::from(next_arg(args, i, "--out-html")?));
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other if !other.starts_with('-') && cfg.input_path.is_none() => {
                cfg.input_path = Some(PathBuf::from(other));
                positional_count += 1;
                i += 1;
            }
            other if !other.starts_with('-') && cfg.scan_path.is_none() => {
                cfg.scan_path = Some(PathBuf::from(other));
                positional_count += 1;
                i += 1;
            }
            other => return Err(DesktopError::Usage(format!("unknown flag '{other}' for open"))),
        }
    }

    // Fail closed on incomplete or conflicting input flags (never silently substitute the passing sample!).
    if cfg.scan_path.is_some() && cfg.input_path.is_none() {
        return Err(DesktopError::Usage(
            "--scan requires a CAD file (<cad> or --input <path>); refusing to substitute sample data".to_string(),
        ));
    }
    if explicit_demo_or_sample && (cfg.input_path.is_some() || cfg.scan_path.is_some()) {
        return Err(DesktopError::Usage(
            "cannot combine --demo/--sample with file path arguments (--input/--scan)".to_string(),
        ));
    }

    if !cfg.explicit_roles && positional_count >= 2 {
        cfg.positional_pair = true;
    }

    if !headless_smoke && out_html.is_some() {
        return Err(DesktopError::Usage(
            "--out-html requires --headless-smoke (in the interactive window, press E to save 3D HTML)".to_string(),
        ));
    }

    if headless_smoke {
        cfg.require_resolved_units = true;
        let png_path = out_png
            .ok_or_else(|| DesktopError::Usage("open --headless-smoke requires --out <file.png>".to_string()))?;
        let report = run_headless_window_smoke_with_html(cfg, &png_path, out_html.as_deref())?;
        if json {
            let mut obj = BTreeMap::new();
            obj.insert("ok".to_string(), CValue::Bool(true));
            obj.insert("mode".to_string(), CValue::Str("headless_smoke".to_string()));
            obj.insert("geometry".to_string(), CValue::Str(report.geometry_label));
            obj.insert("format".to_string(), CValue::Str(report.geometry_format));
            obj.insert("backend".to_string(), CValue::Str(report.backend));
            obj.insert("gpu_policy_backend".to_string(), CValue::Str(report.gpu_policy_backend));
            obj.insert("gpu_fallback".to_string(), CValue::Bool(report.gpu_fallback));
            obj.insert("capture_policy_allowed".to_string(), CValue::Bool(report.capture_policy_allowed));
            obj.insert("comparison_active".to_string(), CValue::Bool(report.comparison_active));
            obj.insert("partial_scan".to_string(), CValue::Bool(report.partial_scan));
            obj.insert("verdict".to_string(), CValue::Str(report.verdict_badge));
            if let Some(wmm) = report.worst_dev_mm {
                obj.insert("worst_dev_mm".to_string(), CValue::Num(wmm));
            }
            obj.insert(
                "initial_frame_digest".to_string(),
                CValue::Str(report.initial_frame_digest.as_str().to_string()),
            );
            obj.insert(
                "orbited_frame_digest".to_string(),
                CValue::Str(report.orbited_frame_digest.as_str().to_string()),
            );
            obj.insert("orbit_changed_pixels".to_string(), CValue::Bool(report.orbit_changed_pixels));
            obj.insert("non_bg_pixels".to_string(), CValue::I64(i64::try_from(report.non_bg_pixels).unwrap_or(0)));
            obj.insert("coverage_pct".to_string(), CValue::Num(report.coverage_pct));
            obj.insert("inspection_conforms".to_string(), CValue::Bool(report.inspection_conforms));
            obj.insert(
                "inspection_characteristics".to_string(),
                CValue::I64(i64::try_from(report.inspection_characteristics).unwrap_or(0)),
            );
            obj.insert("render_info_recorded".to_string(), CValue::Bool(report.render_info_recorded));
            obj.insert(
                "render_3d_passes".to_string(),
                CValue::I64(i64::try_from(report.render_3d_passes).unwrap_or(0)),
            );
            obj.insert("screenshot_path".to_string(), CValue::Str(report.screenshot_path.display().to_string()));
            obj.insert("screenshot_digest".to_string(), CValue::Str(report.screenshot_digest.as_str().to_string()));
            if let Some(hp) = report.html_path {
                obj.insert("html_path".to_string(), CValue::Str(hp.display().to_string()));
            }
            if let Some(hd) = report.html_digest {
                obj.insert("html_digest".to_string(), CValue::Str(hd.as_str().to_string()));
            }
            obj.insert("width".to_string(), CValue::I64(i64::from(report.width)));
            obj.insert("height".to_string(), CValue::I64(i64::from(report.height)));
            write_cvalue_line(out, &CValue::Obj(obj))?;
        } else {
            writeln!(
                out,
                "headless window smoke OK: {} ({}) verdict={} backend={} orbit_changed={} coverage={:.1}% png={}",
                report.geometry_label,
                report.geometry_format,
                report.verdict_badge,
                report.backend,
                report.orbit_changed_pixels,
                report.coverage_pct,
                report.screenshot_path.display()
            )?;
        }
        return Ok(());
    }

    let summary = run_native_window(cfg)?;
    if json {
        let mut obj = BTreeMap::new();
        obj.insert("ok".to_string(), CValue::Bool(true));
        obj.insert("mode".to_string(), CValue::Str("native_window".to_string()));
        obj.insert("frames_presented".to_string(), CValue::I64(i64::try_from(summary.frames_presented).unwrap_or(0)));
        obj.insert("screenshots_saved".to_string(), CValue::I64(i64::try_from(summary.screenshots_saved).unwrap_or(0)));
        obj.insert("geometry".to_string(), CValue::Str(summary.final_geometry_label));
        obj.insert("backend".to_string(), CValue::Str(summary.final_backend));
        write_cvalue_line(out, &CValue::Obj(obj))?;
    } else {
        writeln!(
            out,
            "native window closed cleanly: {} ({} frames, {} screenshots, backend={})",
            summary.final_geometry_label, summary.frames_presented, summary.screenshots_saved, summary.final_backend
        )?;
    }
    Ok(())
}

fn cmd_info(args: &[String], out: &mut dyn Write) -> Result<(), DesktopError> {
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            other => return Err(DesktopError::Usage(format!("unknown flag '{other}' for info"))),
        }
    }
    let session = DesktopSession::new()?;
    let gpu_sel = session.probe_gpu_selection(false);
    let capture_screenshots = session.capture_policy().check(MediaKind::Screenshot).to_string();
    if json {
        let mut obj = BTreeMap::new();
        obj.insert("ok".to_string(), CValue::Bool(true));
        obj.insert("app".to_string(), CValue::Str("fid-desktop".to_string()));
        obj.insert("version".to_string(), CValue::Str(env!("CARGO_PKG_VERSION").to_string()));
        obj.insert(
            "architecture".to_string(),
            CValue::Str("D-070/D-073 (winit + softbuffer + fid-shell + fid-render + fid-render-oracle)".to_string()),
        );
        obj.insert("window_backend".to_string(), CValue::Str("winit+softbuffer".to_string()));
        obj.insert("gpu_policy_backend".to_string(), CValue::Str(gpu_sel.backend.as_str().to_string()));
        obj.insert("gpu_fallback".to_string(), CValue::Bool(gpu_sel.fallback));
        obj.insert("capture_screenshots_policy".to_string(), CValue::Str(capture_screenshots));
        obj.insert(
            "formats".to_string(),
            CValue::Arr(
                ["stl", "obj", "ply", "las", "e57", "step", "gltf", "off", "xyz", "csv"]
                    .into_iter()
                    .map(|s| CValue::Str(s.to_string()))
                    .collect(),
            ),
        );
        obj.insert(
            "themes".to_string(),
            CValue::Arr(["light", "dark", "hc", "floor"].into_iter().map(|s| CValue::Str(s.to_string())).collect()),
        );
        obj.insert("registered_panels".to_string(), CValue::I64(i64::try_from(session.panel_count()).unwrap_or(0)));
        obj.insert("gui_actions".to_string(), CValue::I64(i64::try_from(session.gui_action_count()).unwrap_or(0)));
        obj.insert(
            "palette_commands".to_string(),
            CValue::I64(i64::try_from(session.palette_index().len()).unwrap_or(0)),
        );
        obj.insert("active_layout".to_string(), CValue::Str(session.active_layout_id().to_string()));
        write_cvalue_line(out, &CValue::Obj(obj))?;
    } else {
        writeln!(
            out,
            "fid-desktop {} (D-070 / D-073 Wave 3)\n  window: winit+softbuffer (Win/macOS/Linux)\n  gpu_policy: {} (fallback={})\n  capture_screenshots: {}\n  formats: stl, obj, ply, las, e57, step, gltf, off, xyz, csv\n  themes: light, dark, hc, floor\n  panels: {}, gui_actions: {}, palette_commands: {}, layout: {}",
            env!("CARGO_PKG_VERSION"),
            gpu_sel.backend,
            gpu_sel.fallback,
            capture_screenshots,
            session.panel_count(),
            session.gui_action_count(),
            session.palette_index().len(),
            session.active_layout_id()
        )?;
    }
    Ok(())
}

fn cmd_inspect(args: &[String], out: &mut dyn Write) -> Result<(), DesktopError> {
    let mut input_path: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut unit: Option<LengthUnit> = None;
    let mut theme = ThemeId::Light;
    let mut scale_pct = 100u8;
    let mut cfg = ViewportRenderConfig::default();
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--demo" => {
                input_path = None;
                i += 1;
            }
            "--input" => {
                input_path = Some(PathBuf::from(next_arg(args, i, "--input")?));
                i += 2;
            }
            "--out" => {
                out_dir = Some(PathBuf::from(next_arg(args, i, "--out")?));
                i += 2;
            }
            "--unit" => {
                unit = Some(parse_unit(next_arg(args, i, "--unit")?)?);
                i += 2;
            }
            "--theme" => {
                theme = parse_theme(next_arg(args, i, "--theme")?)?;
                i += 2;
            }
            "--scale" => {
                let raw = next_arg(args, i, "--scale")?;
                let parsed = raw.parse::<u8>().map_err(|_| DesktopError::Usage(format!("invalid --scale '{raw}'")))?;
                UiScale::new(parsed).map_err(|e| DesktopError::Usage(e.to_string()))?;
                scale_pct = parsed;
                i += 2;
            }
            "--view" => {
                let raw = next_arg(args, i, "--view")?;
                cfg.preset =
                    ViewPreset::parse(raw).ok_or_else(|| DesktopError::Usage(format!("invalid --view '{raw}'")))?;
                i += 2;
            }
            "--size" => {
                let (w, h) = parse_size(next_arg(args, i, "--size")?)?;
                cfg.width = w;
                cfg.height = h;
                i += 2;
            }
            "--ssao" => {
                cfg.ssao = parse_on_off(next_arg(args, i, "--ssao")?)?;
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other => return Err(DesktopError::Usage(format!("unknown flag '{other}' for inspect"))),
        }
    }

    let out_dir = out_dir.ok_or_else(|| DesktopError::Usage("--out <dir> is required for inspect".to_string()))?;
    let mut session = DesktopSession::new()?;
    run_inspect_with_session(&mut session, input_path.as_deref(), unit, theme, scale_pct, cfg, &out_dir, json, out)
}

#[allow(clippy::too_many_arguments)]
fn run_inspect_with_session(
    session: &mut DesktopSession,
    input_path: Option<&Path>,
    unit: Option<LengthUnit>,
    theme: ThemeId,
    scale_pct: u8,
    cfg: ViewportRenderConfig,
    out_dir: &Path,
    json: bool,
    out: &mut dyn Write,
) -> Result<(), DesktopError> {
    // Enforce fail-closed machine screenshot policy before rendering or writing any artifacts.
    session.check_capture_allowed(MediaKind::Screenshot)?;
    session.set_theme(theme);
    session.set_scale_pct(scale_pct)?;
    if let Some(p) = input_path {
        let resolved_unit = unit.unwrap_or_else(|| default_unit_for_path(p));
        session.load_file(p, resolved_unit)?;
    }

    let insp = session.run_inspection()?;
    let vp = session.render_3d(cfg)?;
    let shell_frame = session.render_shell_png()?;

    write_regular_file(&out_dir.join("records.json"), &insp.records_json)?;
    write_regular_file(&out_dir.join("form3.csv"), insp.form3_csv.as_bytes())?;
    write_regular_file(&out_dir.join("result-package.zip"), &insp.package_bytes)?;
    write_regular_file(&out_dir.join("viewport.png"), &vp.png_bytes)?;
    write_regular_file(&out_dir.join("shell.png"), &shell_frame.png_bytes)?;

    let mut summary = BTreeMap::new();
    summary.insert("ok".to_string(), CValue::Bool(true));
    summary.insert("geometry".to_string(), CValue::Str(insp.geometry_label.clone()));
    summary.insert("format".to_string(), CValue::Str(insp.geometry_format.clone()));
    summary.insert("overall_conforms".to_string(), CValue::Bool(insp.overall_conforms));
    summary.insert("characteristics".to_string(), CValue::I64(i64::try_from(insp.characteristics.len()).unwrap_or(0)));
    summary.insert("package_digest".to_string(), CValue::Str(insp.package_digest.as_str().to_string()));
    summary.insert("verified_members".to_string(), CValue::I64(i64::try_from(insp.verified_members).unwrap_or(0)));
    summary.insert("viewport_backend".to_string(), CValue::Str(vp.backend.clone()));
    summary.insert("viewport_png_digest".to_string(), CValue::Str(vp.png_digest.as_str().to_string()));
    summary.insert("shell_png_digest".to_string(), CValue::Str(shell_frame.png_digest.as_str().to_string()));
    summary.insert("shell_widgets".to_string(), CValue::I64(i64::try_from(shell_frame.widget_count).unwrap_or(0)));
    summary.insert("shell_ax_nodes".to_string(), CValue::I64(i64::try_from(shell_frame.ax_node_count).unwrap_or(0)));
    if let Some(d) = insp.pmi_plan_digest {
        summary.insert("pmi_plan_digest".to_string(), CValue::Str(d.as_str().to_string()));
    }
    if let Some(d) = insp.pmi_qif_digest {
        summary.insert("pmi_qif_digest".to_string(), CValue::Str(d.as_str().to_string()));
    }
    if let Some(status) = &insp.pmi_proposed_status {
        summary.insert("pmi_proposed_status".to_string(), CValue::Str(status.clone()));
    }

    let summary_bytes = to_canonical_bytes(&CValue::Obj(summary.clone()))
        .map_err(|e| DesktopError::Metrology(format!("session summary JSON: {e}")))?;
    write_regular_file(&out_dir.join("session.json"), &summary_bytes)?;

    if json {
        write_cvalue_line(out, &CValue::Obj(summary))?;
    } else {
        writeln!(
            out,
            "inspected '{}' ({}) -> conforms={}, chars={}, pkg={} ({} members verified), viewport={} ({:.1}% cov), shell={}x{} ({} widgets, {} ax nodes)",
            insp.geometry_label,
            insp.geometry_format,
            insp.overall_conforms,
            insp.characteristics.len(),
            insp.package_digest,
            insp.verified_members,
            vp.backend,
            vp.coverage_pct,
            shell_frame.width,
            shell_frame.height,
            shell_frame.widget_count,
            shell_frame.ax_node_count
        )?;
    }
    Ok(())
}

fn cmd_render(args: &[String], out: &mut dyn Write) -> Result<(), DesktopError> {
    let mut input_path: Option<PathBuf> = None;
    let mut out_file: Option<PathBuf> = None;
    let mut unit: Option<LengthUnit> = None;
    let mut cfg = ViewportRenderConfig::default();
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--demo" => {
                input_path = None;
                i += 1;
            }
            "--input" => {
                input_path = Some(PathBuf::from(next_arg(args, i, "--input")?));
                i += 2;
            }
            "--out" => {
                out_file = Some(PathBuf::from(next_arg(args, i, "--out")?));
                i += 2;
            }
            "--unit" => {
                unit = Some(parse_unit(next_arg(args, i, "--unit")?)?);
                i += 2;
            }
            "--view" => {
                let raw = next_arg(args, i, "--view")?;
                cfg.preset =
                    ViewPreset::parse(raw).ok_or_else(|| DesktopError::Usage(format!("invalid --view '{raw}'")))?;
                i += 2;
            }
            "--size" => {
                let (w, h) = parse_size(next_arg(args, i, "--size")?)?;
                cfg.width = w;
                cfg.height = h;
                i += 2;
            }
            "--ssao" => {
                cfg.ssao = parse_on_off(next_arg(args, i, "--ssao")?)?;
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other => return Err(DesktopError::Usage(format!("unknown flag '{other}' for render"))),
        }
    }

    let out_file =
        out_file.ok_or_else(|| DesktopError::Usage("--out <file.png> is required for render".to_string()))?;
    let mut session = DesktopSession::new()?;
    run_render_with_session(&mut session, input_path.as_deref(), unit, cfg, &out_file, json, out)
}

fn run_render_with_session(
    session: &mut DesktopSession,
    input_path: Option<&Path>,
    unit: Option<LengthUnit>,
    cfg: ViewportRenderConfig,
    out_file: &Path,
    json: bool,
    out: &mut dyn Write,
) -> Result<(), DesktopError> {
    // Enforce fail-closed machine screenshot policy before rendering or writing PNG output.
    session.check_capture_allowed(MediaKind::Screenshot)?;
    if let Some(p) = input_path {
        let resolved_unit = unit.unwrap_or_else(|| default_unit_for_path(p));
        session.load_file(p, resolved_unit)?;
    }
    let vp = session.render_3d(cfg)?;
    write_regular_file(out_file, &vp.png_bytes)?;

    if json {
        let mut obj = BTreeMap::new();
        obj.insert("ok".to_string(), CValue::Bool(true));
        obj.insert("backend".to_string(), CValue::Str(vp.backend));
        obj.insert("width".to_string(), CValue::I64(i64::from(vp.width)));
        obj.insert("height".to_string(), CValue::I64(i64::from(vp.height)));
        obj.insert("non_bg_pixels".to_string(), CValue::I64(i64::try_from(vp.non_bg_pixels).unwrap_or(i64::MAX)));
        obj.insert("png_digest".to_string(), CValue::Str(vp.png_digest.as_str().to_string()));
        obj.insert("scene_digest".to_string(), CValue::Str(vp.scene_digest.as_str().to_string()));
        write_cvalue_line(out, &CValue::Obj(obj))?;
    } else {
        writeln!(
            out,
            "rendered {}x{} via {} ({:.1}% coverage, {}) -> {}",
            vp.width,
            vp.height,
            vp.backend,
            vp.coverage_pct,
            vp.png_digest,
            out_file.display()
        )?;
    }
    Ok(())
}

fn cmd_verify(args: &[String], out: &mut dyn Write) -> Result<(), DesktopError> {
    let mut pkg_path: Option<PathBuf> = None;
    let mut json = false;
    for a in args {
        if a == "--json" {
            json = true;
        } else if a.starts_with('-') {
            return Err(DesktopError::Usage(format!("unknown flag '{a}' for verify")));
        } else if pkg_path.is_none() {
            pkg_path = Some(PathBuf::from(a));
        } else {
            return Err(DesktopError::Usage(format!("unexpected argument '{a}' for verify")));
        }
    }
    let path = pkg_path.ok_or_else(|| DesktopError::Usage("verify requires <package.zip>".to_string()))?;
    let bytes = read_regular_bounded(&path, MAX_IMPORT_BYTES)?;
    let (members, digest) = verify_package_bytes(&bytes)?;
    if json {
        let mut obj = BTreeMap::new();
        obj.insert("ok".to_string(), CValue::Bool(true));
        obj.insert("status".to_string(), CValue::Str("VERIFIED".to_string()));
        obj.insert("members".to_string(), CValue::I64(i64::try_from(members).unwrap_or(0)));
        obj.insert("package_digest".to_string(), CValue::Str(digest.as_str().to_string()));
        write_cvalue_line(out, &CValue::Obj(obj))?;
    } else {
        writeln!(out, "VERIFIED {} ({} members, {})", path.display(), members, digest)?;
    }
    Ok(())
}

fn cmd_audit_ui(args: &[String], out: &mut dyn Write) -> Result<(), DesktopError> {
    let mut out_dir: Option<PathBuf> = None;
    let mut repo_root: Option<PathBuf> = None;
    let mut json = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                out_dir = Some(PathBuf::from(next_arg(args, i, "--out")?));
                i += 2;
            }
            "--repo-root" => {
                repo_root = Some(PathBuf::from(next_arg(args, i, "--repo-root")?));
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other => return Err(DesktopError::Usage(format!("unknown flag '{other}' for audit-ui"))),
        }
    }
    let out_dir = out_dir.ok_or_else(|| DesktopError::Usage("--out <dir> is required for audit-ui".to_string()))?;
    let root = match repo_root {
        Some(p) => p,
        None => default_repo_root()?,
    };
    let session = DesktopSession::new()?;
    let summary = session.export_audit_ui(&root, &out_dir)?;
    if json {
        let mut obj = BTreeMap::new();
        obj.insert("ok".to_string(), CValue::Bool(true));
        obj.insert("frames_exported".to_string(), CValue::I64(i64::try_from(summary.frames_exported).unwrap_or(0)));
        obj.insert(
            "status_pairs_exported".to_string(),
            CValue::I64(i64::try_from(summary.status_pairs_exported).unwrap_or(0)),
        );
        obj.insert("manifest_digest".to_string(), CValue::Str(summary.manifest_digest.as_str().to_string()));
        write_cvalue_line(out, &CValue::Obj(obj))?;
    } else {
        writeln!(
            out,
            "exported {} audit-ui frames ({} status pairs, {}) -> {}",
            summary.frames_exported,
            summary.status_pairs_exported,
            summary.manifest_digest,
            out_dir.display()
        )?;
    }
    Ok(())
}

/// Hard per-line byte bound for interactive REPL input (`CONSTITUTION §8`).
pub const MAX_REPL_LINE_BYTES: usize = 64 * 1024;

/// Executes an interactive line-oriented desktop session REPL, writing one canonical JSON line
/// per command (`status`, `theme`, `scale`, `layout`, `palette`, `load`, `inspect`, `demo`, `quit`).
pub fn run_repl<R: io::BufRead>(mut reader: R, out: &mut dyn Write) -> Result<(), DesktopError> {
    let mut session = DesktopSession::new()?;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n =
            io::Read::take(&mut reader, (MAX_REPL_LINE_BYTES as u64).saturating_add(1)).read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        if buf.len() > MAX_REPL_LINE_BYTES {
            let resp = err_cv("desktop.usage", &format!("REPL line exceeded {MAX_REPL_LINE_BYTES}-byte limit"));
            write_cvalue_line(out, &resp)?;
            // Drain remainder of the oversized line without growing memory, only if '\n' was not already consumed.
            if !buf.ends_with(b"\n") {
                loop {
                    let avail = reader.fill_buf()?;
                    if avail.is_empty() {
                        break;
                    }
                    if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
                        reader.consume(pos + 1);
                        break;
                    }
                    let len = avail.len();
                    reader.consume(len);
                }
            }
            continue;
        }
        let line = match String::from_utf8(buf.clone()) {
            Ok(s) => s,
            Err(_) => {
                write_cvalue_line(out, &err_cv("desktop.usage", "REPL line is not valid UTF-8"))?;
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        let cmd = parts[0];
        let resp = match cmd {
            "quit" | "exit" => {
                if parts.len() != 1 {
                    err_cv("desktop.usage", &format!("usage: {cmd}"))
                } else {
                    let mut obj = BTreeMap::new();
                    obj.insert("ok".to_string(), CValue::Bool(true));
                    obj.insert("event".to_string(), CValue::Str("bye".to_string()));
                    write_cvalue_line(out, &CValue::Obj(obj))?;
                    break;
                }
            }
            "status" => {
                if parts.len() != 1 {
                    err_cv("desktop.usage", "usage: status")
                } else {
                    let mut obj = BTreeMap::new();
                    obj.insert("ok".to_string(), CValue::Bool(true));
                    obj.insert("geometry".to_string(), CValue::Str(session.geometry().label.clone()));
                    obj.insert("theme".to_string(), CValue::Str(session.active_theme().as_str().to_string()));
                    obj.insert("scale_pct".to_string(), CValue::I64(i64::from(session.ui_scale().percent())));
                    obj.insert("layout".to_string(), CValue::Str(session.active_layout_id().to_string()));
                    obj.insert("has_inspection".to_string(), CValue::Bool(session.last_inspection().is_some()));
                    CValue::Obj(obj)
                }
            }
            "theme" => match parts.as_slice() {
                ["theme", raw_theme] => match parse_theme(raw_theme) {
                    Ok(t) => {
                        session.set_theme(t);
                        ok_kv("theme", t.as_str())
                    }
                    Err(_) => err_cv("desktop.usage", "usage: theme light|dark|hc|floor"),
                },
                _ => err_cv("desktop.usage", "usage: theme light|dark|hc|floor"),
            },
            "scale" => match parts.as_slice() {
                ["scale", raw_scale] => match raw_scale.parse::<u8>().ok() {
                    Some(pct) => match session.set_scale_pct(pct) {
                        Ok(()) => ok_kv("scale_pct", &pct.to_string()),
                        Err(e) => err_cv(e.code(), &e.to_string()),
                    },
                    None => err_cv("desktop.usage", "usage: scale 75|100|125|150|175|200"),
                },
                _ => err_cv("desktop.usage", "usage: scale 75|100|125|150|175|200"),
            },
            "layout" => match parts.as_slice() {
                ["layout", id] => match session.apply_layout(id) {
                    Ok(applied) => ok_kv("layout", &applied),
                    Err(e) => err_cv(e.code(), &e.to_string()),
                },
                _ => err_cv("desktop.usage", "usage: layout inspector|programmer|reviewer"),
            },
            "palette" => {
                let q = parts.get(1..).map(|s| s.join(" ")).unwrap_or_default();
                let hits = session.search_palette(&q);
                let mut obj = BTreeMap::new();
                obj.insert("ok".to_string(), CValue::Bool(true));
                obj.insert("count".to_string(), CValue::I64(i64::try_from(hits.len()).unwrap_or(0)));
                obj.insert(
                    "matches".to_string(),
                    CValue::Arr(
                        hits.into_iter()
                            .take(16)
                            .map(|(id, lbl)| {
                                let mut m = BTreeMap::new();
                                m.insert("id".to_string(), CValue::Str(id));
                                m.insert("label".to_string(), CValue::Str(lbl));
                                CValue::Obj(m)
                            })
                            .collect(),
                    ),
                );
                CValue::Obj(obj)
            }
            "load" => {
                let raw_args = trimmed.strip_prefix("load").unwrap_or("").trim();
                match parse_repl_load_args(raw_args) {
                    Ok((raw_path, explicit_unit)) => {
                        let path = Path::new(&raw_path);
                        let unit = explicit_unit.unwrap_or_else(|| default_unit_for_path(path));
                        match session.load_file(path, unit) {
                            Ok(()) => {
                                let mut obj = BTreeMap::new();
                                obj.insert("ok".to_string(), CValue::Bool(true));
                                obj.insert("geometry".to_string(), CValue::Str(session.geometry().label.clone()));
                                obj.insert(
                                    "format".to_string(),
                                    CValue::Str(session.geometry().format.as_str().to_string()),
                                );
                                obj.insert(
                                    "input_digest".to_string(),
                                    CValue::Str(session.geometry().input_digest.as_str().to_string()),
                                );
                                CValue::Obj(obj)
                            }
                            Err(e) => err_cv(e.code(), &e.to_string()),
                        }
                    }
                    Err(e) => err_cv(e.code(), &e.to_string()),
                }
            }
            "demo" => {
                if parts.len() != 1 {
                    err_cv("desktop.usage", "usage: demo")
                } else {
                    session.load_demo();
                    ok_kv("geometry", &session.geometry().label)
                }
            }
            "inspect" => {
                if parts.len() != 1 {
                    err_cv("desktop.usage", "usage: inspect")
                } else {
                    match session.run_inspection() {
                        Ok(insp) => {
                            let mut obj = BTreeMap::new();
                            obj.insert("ok".to_string(), CValue::Bool(true));
                            obj.insert("overall_conforms".to_string(), CValue::Bool(insp.overall_conforms));
                            obj.insert(
                                "package_digest".to_string(),
                                CValue::Str(insp.package_digest.as_str().to_string()),
                            );
                            obj.insert(
                                "verified_members".to_string(),
                                CValue::I64(i64::try_from(insp.verified_members).unwrap_or(0)),
                            );
                            if let Some(d) = insp.pmi_plan_digest {
                                obj.insert("pmi_plan_digest".to_string(), CValue::Str(d.as_str().to_string()));
                            }
                            if let Some(status) = &insp.pmi_proposed_status {
                                obj.insert("pmi_proposed_status".to_string(), CValue::Str(status.clone()));
                            }
                            CValue::Obj(obj)
                        }
                        Err(e) => err_cv(e.code(), &e.to_string()),
                    }
                }
            }
            other => err_cv("desktop.usage", &format!("unknown REPL command '{other}'")),
        };
        write_cvalue_line(out, &resp)?;
    }
    Ok(())
}

fn default_unit_for_path(path: &Path) -> LengthUnit {
    match path.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("las" | "e57" | "glb" | "gltf") => LengthUnit::M,
        _ => LengthUnit::Mm,
    }
}

fn has_geometry_extension(raw: &str) -> bool {
    matches!(
        Path::new(raw).extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref(),
        Some("stl" | "obj" | "ply" | "las" | "e57" | "stp" | "step" | "glb" | "gltf" | "off")
    )
}

/// Parses REPL `load <path> [m|mm|in]` arguments, supporting `"..."` / `'...'` quoted paths as well
/// as unquoted paths containing spaces (e.g. `C:\Users\Jane Doe\part.off mm`), while rejecting
/// unterminated quotes, invalid units, and trailing garbage tokens with [`DesktopError::Usage`].
fn parse_repl_load_args(rest: &str) -> Result<(String, Option<LengthUnit>), DesktopError> {
    let rest = rest.trim();
    if rest.is_empty() {
        return Err(DesktopError::Usage("usage: load <path> [m|mm|in]".to_string()));
    }
    if let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'') {
        let after_open = &rest[quote.len_utf8()..];
        let Some(close_idx) = after_open.find(quote) else {
            return Err(DesktopError::Usage("unterminated quoted path in load command".to_string()));
        };
        let raw_path = &after_open[..close_idx];
        if raw_path.is_empty() {
            return Err(DesktopError::Usage("usage: load <path> [m|mm|in]".to_string()));
        }
        let after_close = &after_open[close_idx + quote.len_utf8()..];
        if !after_close.is_empty() && !after_close.starts_with(char::is_whitespace) {
            return Err(DesktopError::Usage("usage: load <path> [m|mm|in]".to_string()));
        }
        let tail: Vec<&str> = after_close.split_whitespace().collect();
        return match tail.as_slice() {
            [] => Ok((raw_path.to_string(), None)),
            [raw_unit] => Ok((raw_path.to_string(), Some(parse_unit(raw_unit)?))),
            _ => Err(DesktopError::Usage("usage: load <path> [m|mm|in]".to_string())),
        };
    }

    for (idx, ch) in rest.char_indices().rev() {
        if ch.is_whitespace() {
            let prefix = rest[..idx].trim_end();
            let suffix = rest[idx..].trim_start();
            if !prefix.is_empty()
                && has_geometry_extension(prefix)
                && !suffix.contains('/')
                && !suffix.contains('\\')
                && !has_geometry_extension(suffix)
            {
                let tail: Vec<&str> = suffix.split_whitespace().collect();
                return match tail.as_slice() {
                    [raw_unit] => Ok((prefix.to_string(), Some(parse_unit(raw_unit)?))),
                    _ => Err(DesktopError::Usage("usage: load <path> [m|mm|in]".to_string())),
                };
            }
        }
    }
    if let Some(split_pos) = rest.rfind(char::is_whitespace) {
        let head = rest[..split_pos].trim_end();
        let last = rest[split_pos..].trim_start();
        if let Some(unit) = (!head.is_empty()).then(|| parse_unit(last).ok()).flatten() {
            return Ok((head.to_string(), Some(unit)));
        }
    }
    Ok((rest.to_string(), None))
}

fn ok_kv(k: &str, v: &str) -> CValue {
    let mut obj = BTreeMap::new();
    obj.insert("ok".to_string(), CValue::Bool(true));
    obj.insert(k.to_string(), CValue::Str(v.to_string()));
    CValue::Obj(obj)
}

fn err_cv(code: &str, msg: &str) -> CValue {
    let mut obj = BTreeMap::new();
    obj.insert("ok".to_string(), CValue::Bool(false));
    obj.insert("code".to_string(), CValue::Str(code.to_string()));
    obj.insert("message".to_string(), CValue::Str(msg.to_string()));
    CValue::Obj(obj)
}

fn write_cvalue_line(out: &mut dyn Write, v: &CValue) -> Result<(), DesktopError> {
    let bytes = to_canonical_bytes(v).map_err(|e| DesktopError::Metrology(format!("canonical JSON: {e}")))?;
    out.write_all(&bytes)?;
    out.write_all(b"\n")?;
    Ok(())
}

fn next_arg<'a>(args: &'a [String], i: usize, flag: &str) -> Result<&'a str, DesktopError> {
    args.get(i + 1).map(String::as_str).ok_or_else(|| DesktopError::Usage(format!("{flag} requires a value")))
}

fn parse_unit(raw: &str) -> Result<LengthUnit, DesktopError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "m" | "meter" | "metre" => Ok(LengthUnit::M),
        "mm" | "millimeter" | "millimetre" => Ok(LengthUnit::Mm),
        "in" | "inch" | "inches" => Ok(LengthUnit::In),
        other => Err(DesktopError::Usage(format!("unsupported unit '{other}' (expected m|mm|in)"))),
    }
}

fn parse_theme(raw: &str) -> Result<ThemeId, DesktopError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "light" => Ok(ThemeId::Light),
        "dark" => Ok(ThemeId::Dark),
        "hc" | "high-contrast" => Ok(ThemeId::Hc),
        "floor" | "shop-floor" => Ok(ThemeId::Floor),
        other => Err(DesktopError::Usage(format!("unknown theme '{other}' (expected light|dark|hc|floor)"))),
    }
}

fn parse_size(raw: &str) -> Result<(u32, u32), DesktopError> {
    let (ws, hs) = raw
        .split_once('x')
        .or_else(|| raw.split_once('X'))
        .ok_or_else(|| DesktopError::Usage(format!("invalid --size '{raw}' (expected WxH)")))?;
    let w = ws.parse::<u32>().map_err(|_| DesktopError::Usage(format!("invalid width in '{raw}'")))?;
    let h = hs.parse::<u32>().map_err(|_| DesktopError::Usage(format!("invalid height in '{raw}'")))?;
    if !(16..=4096).contains(&w) || !(16..=4096).contains(&h) {
        return Err(DesktopError::Usage(format!("viewport dimensions {w}x{h} out of bounds (16..=4096)")));
    }
    Ok((w, h))
}

fn parse_on_off(raw: &str) -> Result<bool, DesktopError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        other => Err(DesktopError::Usage(format!("expected on|off, got '{other}'"))),
    }
}

fn default_repo_root() -> Result<PathBuf, DesktopError> {
    if let Ok(cwd) = std::env::current_dir() {
        let mut cur: Option<&Path> = Some(cwd.as_path());
        while let Some(dir) = cur {
            if dir.join("design").join("tokens").is_dir() {
                return Ok(dir.to_path_buf());
            }
            cur = dir.parent();
        }
    }
    if let Some(root) = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .filter(|root| root.join("design").join("tokens").is_dir())
    {
        return Ok(root.to_path_buf());
    }
    Err(DesktopError::Usage(
        "cannot locate design/tokens directory from current working directory; pass --repo-root <dir>".to_string(),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::window::{WindowAction, WindowConfig, WindowSessionState};
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempGuard(PathBuf);

    impl TempGuard {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU32 = AtomicU32::new(0);
            let id = SEQ.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("fid-desktop-cli-cap-{tag}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn forbidden_machine_policy_blocks_window_and_cli_render_and_inspect_with_zero_files() {
        let dir = TempGuard::new("forbid-all");
        let user_settings = dir.0.join("user-settings.json");
        let machine_settings = dir.0.join("machine-settings.json");
        fs::write(&machine_settings, r#"{"format":"fid-settings/1","values":{"capture.screenshots":"forbidden"}}"#)
            .expect("write machine settings");

        // 1. WindowAction::CaptureScreenshot fails closed with zero file created.
        let cfg = WindowConfig {
            width: 320,
            height: 240,
            force_software: true,
            screenshot_dir: dir.0.clone(),
            ..WindowConfig::default()
        };
        let mut win = WindowSessionState::new(cfg).expect("window state");
        win.session_mut().set_capture_policy_paths(user_settings.clone(), machine_settings.clone());
        let win_png = dir.0.join("window-blocked.png");
        let err = win
            .apply_action(WindowAction::CaptureScreenshot { out_path: Some(win_png.clone()) })
            .expect_err("CaptureScreenshot must fail closed when forbidden");
        assert!(matches!(err, DesktopError::Capture(_)));
        assert!(!win_png.exists(), "window screenshot must not write any file when forbidden");

        // 1b. WindowAction::ExportShareHtml also fails closed with zero file created.
        let win_html = dir.0.join("window-blocked.html");
        let html_err = win
            .apply_action(WindowAction::ExportShareHtml { out_path: Some(win_html.clone()) })
            .expect_err("ExportShareHtml must fail closed when capture.screenshots=forbidden");
        assert!(matches!(html_err, DesktopError::Capture(_)));
        assert!(!win_html.exists(), "3D HTML share must not write any file when forbidden");

        // 2. CLI `render` fails closed before writing any PNG.
        let mut render_session = DesktopSession::new().expect("session");
        render_session.set_capture_policy_paths(user_settings.clone(), machine_settings.clone());
        let render_png = dir.0.join("render-blocked.png");
        let mut out = Vec::new();
        let err = run_render_with_session(
            &mut render_session,
            None,
            None,
            ViewportRenderConfig { width: 160, height: 120, force_software: true, ..ViewportRenderConfig::default() },
            &render_png,
            true,
            &mut out,
        )
        .expect_err("CLI render must fail closed when capture.screenshots=forbidden");
        assert!(matches!(err, DesktopError::Capture(_)));
        assert!(!render_png.exists(), "CLI render must not write PNG when forbidden");

        // 3. CLI `inspect` fails closed before writing any partial outputs (records/csv/zip/pngs).
        let mut inspect_session = DesktopSession::new().expect("session");
        inspect_session.set_capture_policy_paths(user_settings.clone(), machine_settings.clone());
        let inspect_dir = dir.0.join("inspect-blocked");
        let mut out2 = Vec::new();
        let err = run_inspect_with_session(
            &mut inspect_session,
            None,
            None,
            ThemeId::Dark,
            100,
            ViewportRenderConfig { width: 160, height: 120, force_software: true, ..ViewportRenderConfig::default() },
            &inspect_dir,
            true,
            &mut out2,
        )
        .expect_err("CLI inspect must fail closed when capture.screenshots=forbidden");
        assert!(matches!(err, DesktopError::Capture(_)));
        assert!(!inspect_dir.exists(), "CLI inspect must write zero partial artifacts when forbidden");

        // 4. Corrupted machine settings JSON also fails closed.
        fs::write(&machine_settings, b"{corrupt").expect("write corrupt settings");
        assert!(inspect_session.check_capture_allowed(MediaKind::Screenshot).is_err());

        // 5. Missing, relative, or UNC Windows `%ProgramData%` fail closed on every OS, and an
        //    absent explicit machine settings file resolves cleanly to Allow default.
        let policy_no_root = DesktopSession::capture_policy_from_env_for_test("windows", |_| None, None);
        assert!(!policy_no_root.check(MediaKind::Screenshot).is_allowed());

        let policy_rel = DesktopSession::capture_policy_from_env_for_test(
            "windows",
            |k| (k == "ProgramData").then(|| std::ffi::OsString::from("relative\\pd")),
            None,
        );
        assert!(!policy_rel.check(MediaKind::Screenshot).is_allowed());

        let policy_unc = DesktopSession::capture_policy_from_env_for_test(
            "windows",
            |k| (k == "ProgramData").then(|| std::ffi::OsString::from(r"\\evil\share")),
            None,
        );
        assert!(!policy_unc.check(MediaKind::Screenshot).is_allowed());

        let absent_machine = dir.0.join("absent-machine").join("settings.json");
        let policy_absent_explicit = DesktopSession::capture_policy_from_paths(user_settings.clone(), absent_machine);
        assert!(policy_absent_explicit.check(MediaKind::Screenshot).is_allowed());

        // 6. Registry ProfileList parser supports default & relocated ProgramData and rejects spoofs.
        let reg_default = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList\r\n    ProgramData    REG_EXPAND_SZ    %SystemDrive%\\ProgramData\r\n";
        assert_eq!(
            DesktopSession::parse_windows_profilelist_program_data_for_test(reg_default, "C:"),
            Some(PathBuf::from(r"C:\ProgramData"))
        );
        let reg_relocated = "    ProgramData    REG_SZ    D:\\EnterpriseData\n";
        assert_eq!(
            DesktopSession::parse_windows_profilelist_program_data_for_test(reg_relocated, "C:"),
            Some(PathBuf::from(r"D:\EnterpriseData"))
        );
        for bad_reg in [
            "    ProgramData    REG_EXPAND_SZ    %CUSTOM%\\ProgramData\n",
            "    ProgramData    REG_SZ    \\\\server\\share\\ProgramData\n",
            "    ProgramData    REG_SZ    relative\\ProgramData\n",
            "    ProgramData    REG_SZ    C:\\ProgramData\\..\\evil\n",
        ] {
            assert_eq!(
                DesktopSession::parse_windows_profilelist_program_data_for_test(bad_reg, "C:"),
                None,
                "must reject malformed registry value: {bad_reg:?}"
            );
        }

        // 7. Windows-filesystem authoritative root matching, redirection refusal, and junction refusal.
        #[cfg(target_os = "windows")]
        {
            let auth_dir = dir.0.join("auth-programdata");
            let spoof_dir = dir.0.join("spoof-programdata");
            fs::create_dir_all(&auth_dir).expect("create auth dir");
            fs::create_dir_all(&spoof_dir).expect("create spoof dir");

            let policy_redirect = DesktopSession::capture_policy_from_env_for_test(
                "windows",
                |k| (k == "ProgramData").then(|| spoof_dir.as_os_str().to_os_string()),
                Some(&auth_dir),
            );
            assert!(
                !policy_redirect.check(MediaKind::Screenshot).is_allowed(),
                "redirected absolute ProgramData must fail closed"
            );

            let policy_absent = DesktopSession::capture_policy_from_env_for_test(
                "windows",
                |k| (k == "ProgramData").then(|| auth_dir.as_os_str().to_os_string()),
                Some(&auth_dir),
            );
            assert!(policy_absent.check(MediaKind::Screenshot).is_allowed());

            // NTFS directory junction pointing at auth_dir must be caught BEFORE canonicalize and fail closed.
            let junction_dir = dir.0.join("junction-programdata");
            let mk_status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction_dir)
                .arg(&auth_dir)
                .status()
                .expect("create NTFS directory junction");
            assert!(mk_status.success(), "mklink /J should succeed without elevation");
            let policy_junction = DesktopSession::capture_policy_from_env_for_test(
                "windows",
                |k| (k == "ProgramData").then(|| junction_dir.as_os_str().to_os_string()),
                Some(&auth_dir),
            );
            assert!(
                !policy_junction.check(MediaKind::Screenshot).is_allowed(),
                "NTFS junction ProgramData root must fail closed before canonicalize"
            );
            let _ = fs::remove_dir(&junction_dir);
        }
    }
}
